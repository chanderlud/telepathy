//! A frontend that stops answering a callback holds no backend resource. Each
//! test parks one observation inside the frontend (the statistics post, a chat
//! delivery or the terminal `CallEnded`) and requires the call slot, the call
//! controller and `shutdown()` to make progress without it.
//!
//! Findings: call-video-1 (docs/findings/2026-12-18-network-race-audit/call-video.md),
//! call-video-2-1 (call-video-2.md), room-media-1 (room-media.md) and
//! session-3 (session.md).

use crate::common;
use crate::common::{
    CallEndedPark, CallbackCapturingAudioHost, ClientHarness, DEFAULT_SAMPLE_RATE, Observe,
    PendingAcceptProbe, RecordingCoreCallbacks, StreamErrorProbe, TwoClientShutdownGuard,
    assert_call_slot_idle, build_client, build_client_with_accept_probe,
    build_client_with_call_ended_park, call_state_snapshot, in_process_network_config,
    init_test_tracing, observe, shared_relay_map, start_ready_manager, wait_for_connected,
    wait_for_log_line, wait_for_sessions, wait_for_slot_idle,
};
use iroh::{RelayMap, SecretKey};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::overlay::Overlay;
use telepathy_core::types::Contact;
use telepathy_core::types::{CallState, CodecConfig, ScreenshareConfig};
use tokio::sync::Notify;
use tokio::time::timeout;

/// The observation a [`CallbackPark`] holds inside the frontend.
#[derive(Clone, Copy)]
enum ParkedCallback {
    /// `statistics_collector` awaits `post(...)` inline in its
    /// `update_interval` arm, so a parked `post` keeps the collector from
    /// observing its cancellation; `CallAudio::stop` then blocks on the
    /// statistics join inside `run_direct_call`, before `call_handshake`
    /// releases the call slot.
    Statistics,
    /// `call_controller` awaits `message_received` inline in its `select!`
    /// loop, so a parked chat delivery keeps the loop from reading the peer's
    /// `Goodbye` or observing `end_call` and `stop_session`; the call slot
    /// stays `ActiveDirect` until the frontend answers.
    MessageReceived,
}

/// Parks one observation once armed, until released.
#[derive(Clone)]
struct CallbackPark {
    callback: ParkedCallback,
    armed: Arc<AtomicBool>,
    entered: Arc<AtomicUsize>,
    entered_notify: Arc<Notify>,
    released: Arc<AtomicBool>,
    released_notify: Arc<Notify>,
}

impl CallbackPark {
    fn new(callback: ParkedCallback) -> Self {
        Self {
            callback,
            armed: Arc::default(),
            entered: Arc::default(),
            entered_notify: Arc::default(),
            released: Arc::default(),
            released_notify: Arc::default(),
        }
    }

    fn arm(&self) {
        self.armed.store(true, Relaxed);
    }

    async fn wait_entered(&self) {
        loop {
            let notified = self.entered_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.entered.load(Relaxed) >= 1 {
                return;
            }
            notified.await;
        }
    }

    fn release(&self) {
        self.released.store(true, Relaxed);
        self.released_notify.notify_waiters();
    }

    async fn wait_released(&self) {
        let notified = self.released_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.released.load(Relaxed) {
            return;
        }
        self.entered.fetch_add(1, Relaxed);
        self.entered_notify.notify_waiters();
        notified.await;
    }

    /// An observation hook that resolves at once until the park is armed, then
    /// waits for [`Self::release`].
    fn hook<A>(&self) -> Observe<A> {
        let park = self.clone();
        observe(move |_| {
            let park = park.clone();
            Box::pin(async move {
                if park.armed.load(Relaxed) {
                    park.wait_released().await;
                }
            })
        })
    }
}

/// Every observation resolves immediately except the parked one once the park
/// is armed. Mirrors `recording_callbacks` in `common.rs`, which has no
/// control point for statistics or chat delivery.
fn parked_callbacks(
    contacts: Vec<Contact>,
    call_states: Arc<Mutex<Vec<CallState>>>,
    park: CallbackPark,
) -> RecordingCoreCallbacks {
    let call_state: Observe<CallState> = observe(move |state| {
        let call_states = call_states.clone();
        Box::pin(async move {
            call_states.lock().unwrap().push(state);
        })
    });
    let mut callbacks = RecordingCoreCallbacks::default();
    callbacks.contacts = contacts;
    callbacks.call_state = Some(call_state);
    match park.callback {
        ParkedCallback::Statistics => callbacks.statistics = Some(park.hook()),
        ParkedCallback::MessageReceived => callbacks.message_received = Some(park.hook()),
    }
    callbacks
}

fn mock_host() -> MockAudioHost<MockAudioInput, MockAudioOutput> {
    MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    )
}

async fn build_client_with_park(
    relay_map: &RelayMap,
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    call_states: Arc<Mutex<Vec<CallState>>>,
    park: CallbackPark,
) -> ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>> {
    let network_config = in_process_network_config(0, relay_map);
    let mock = parked_callbacks(contacts.clone(), call_states, park);
    let mut telepathy: common::RecordingTelepathyHandle<_> = TelepathyHandle::new(
        mock_host(),
        &network_config,
        &ScreenshareConfig::default(),
        &Overlay::default(),
        codec_config,
        mock,
    );
    start_ready_manager(&mut telepathy, &identity, &contacts).await;

    ClientHarness {
        telepathy,
        is_active: Arc::new(AtomicBool::new(false)),
        contact_lookup_probe: Default::default(),
        session_status_probe: Default::default(),
    }
}

fn is_call_ended(state: &CallState) -> bool {
    matches!(state, CallState::CallEnded(..))
}

/// Releases the park when the test unwinds, so a failing assertion never leaves
/// the session task pinned on the statistics join while the shutdown guard runs.
struct ReleaseOnDrop(CallbackPark);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        self.0.release();
    }
}

/// Finding `call-video-1`
/// (docs/findings/2026-12-18-network-race-audit/call-video.md#call-video-1).
///
/// Mechanism: `run_direct_call` awaits `audio.stop()` before `call_handshake`
/// releases the call slot, and `CallAudio::stop` joins the statistics collector,
/// whose loop awaits `callback.post(...)` inline. A frontend that stops answering
/// `post` therefore pins the whole call teardown after the controller has exited:
/// the slot stays `ActiveDirect`, no `CallEnded` is delivered, and every later
/// call on the client fails with `CallAlreadyActive`.
///
/// Interleaving forced by the test:
/// 1. Alice and Bob reach `Connected`.
/// 2. Alice's statistics collector is parked inside `post` (observable via
///    `entered`), so it can no longer observe its cancellation.
/// 3. Bob hangs up. Alice's controller reads the `Goodbye` and returns
///    (`call_controller_result`); her teardown then parks on the statistics join.
/// 4. Within a bounded window Alice must observe `CallEnded` and her slot must
///    be idle. On the current code neither happens and a redial fails with
///    `CallAlreadyActive`.
#[tokio::test(flavor = "multi_thread")]
async fn race_audit_call_video_parked_statistics_post_pins_call_teardown() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("audit-video-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("audit-video-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_b = PendingAcceptProbe::default();
    let park_a = CallbackPark::new(ParkedCallback::Statistics);

    let client_a = build_client_with_park(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        call_states_a.clone(),
        park_a.clone(),
    )
    .await;
    let client_b = build_client_with_accept_probe(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        mock_host(),
        call_states_b.clone(),
        accept_probe_b.clone(),
    )
    .await;
    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };
    // Declared after the shutdown guard so it drops first on unwind.
    let _release_park_on_unwind = ReleaseOnDrop(park_a.clone());

    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice starts the call");
    accept_probe_b.wait_opened().await;
    accept_probe_b.accept();
    wait_for_connected(&call_states_a, "alice connects").await;
    wait_for_connected(&call_states_b, "bob connects").await;

    // Park Alice's statistics collector inside `post` so it cannot observe its
    // cancellation once the call ends.
    park_a.arm();
    tokio::time::timeout(Duration::from_secs(10), park_a.wait_entered())
        .await
        .expect("alice's statistics collector parks inside `post` once armed");

    // Bob hangs up; Alice's controller exits on the Goodbye and her teardown
    // blocks on the statistics join with the slot still held.
    client_b.telepathy.end_call().await;
    wait_for_log_line(
        &["call_controller_result"],
        "alice's call controller exits on bob's goodbye",
    )
    .await;

    // Bounded window for the terminal state the frontend needs.
    let window = Duration::from_secs(3);
    let deadline = tokio::time::Instant::now() + window;
    loop {
        if call_state_snapshot(&call_states_a)
            .iter()
            .any(is_call_ended)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "call-video-1: alice must observe CallEnded after bob hung up even while her +             frontend stops answering statistics posts; observed {:?}, slot {:?}",
            call_state_snapshot(&call_states_a),
            client_a.telepathy.call_slot().snapshot().map(|s| s.state)
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_call_slot_idle_after_teardown(&client_a).await;

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

async fn assert_call_slot_idle_after_teardown(
    client: &ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let state = client
            .telepathy
            .call_slot()
            .snapshot()
            .expect("call slot snapshot")
            .state;
        if state == CallSlotState::Idle {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "call-video-1: the call slot must be released after the remote hang-up even while \
             the frontend stops answering statistics posts; slot {state:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Both clients of one parked-chat call, in the state finding `call-video-2-1`
/// needs: Alice and Bob `Connected`, Alice's `message_received` park armed and
/// her controller inside the callback. Dropping it releases the park first so a
/// failed assertion never pins the shutdown that follows.
struct ParkedChatCall {
    client_a: ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    client_b: ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    contact_a: Contact,
    contact_b: Contact,
    call_states_a: Arc<Mutex<Vec<CallState>>>,
    park_a: CallbackPark,
    shutdown_done: bool,
}

impl Drop for ParkedChatCall {
    fn drop(&mut self) {
        self.park_a.release();
        if self.shutdown_done {
            return;
        }
        let a = &self.client_a;
        let b = &self.client_b;
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                a.telepathy.shutdown().await;
                b.telepathy.shutdown().await;
            })
        });
    }
}

impl ParkedChatCall {
    async fn enter(label: &str) -> Self {
        let relay_map = shared_relay_map();
        let codec_config = CodecConfig::new(true, true, 5.0);
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        let contact_a = Contact::new(
            format!("audit-video2-a-{label}"),
            key_a.public().to_string(),
        )
        .expect("contact a invalid");
        let contact_b = Contact::new(
            format!("audit-video2-b-{label}"),
            key_b.public().to_string(),
        )
        .expect("contact b invalid");

        let call_states_a = Arc::new(Mutex::new(Vec::new()));
        let call_states_b = Arc::new(Mutex::new(Vec::new()));
        let accept_probe_b = PendingAcceptProbe::default();
        let park_a = CallbackPark::new(ParkedCallback::MessageReceived);

        let client_a = build_client_with_park(
            relay_map,
            key_a,
            vec![contact_b.clone()],
            &codec_config,
            call_states_a.clone(),
            park_a.clone(),
        )
        .await;
        let client_b = build_client_with_accept_probe(
            relay_map,
            key_b,
            vec![contact_a.clone()],
            &codec_config,
            mock_host(),
            call_states_b.clone(),
            accept_probe_b.clone(),
        )
        .await;
        let call = Self {
            client_a,
            client_b,
            contact_a,
            contact_b,
            call_states_a,
            park_a,
            shutdown_done: false,
        };

        call.client_a.telepathy.start_session(&call.contact_b).await;
        wait_for_sessions(
            &call.client_a,
            &call.contact_b,
            &call.client_b,
            &call.contact_a,
        )
        .await;

        call.client_a
            .telepathy
            .start_call(&call.contact_b)
            .await
            .expect("alice starts the call");
        accept_probe_b.wait_opened().await;
        accept_probe_b.accept();
        wait_for_connected(&call.call_states_a, "alice connects").await;
        wait_for_connected(&call_states_b, "bob connects").await;

        // Park Alice's chat delivery, then have Bob send one line so Alice's
        // controller is inside `message_received` before anything else happens.
        call.park_a.arm();
        let mut chat =
            call.client_b
                .telepathy
                .build_chat(&call.contact_a, "stats?".to_string(), Vec::new());
        call.client_b
            .telepathy
            .send_chat(&mut chat)
            .await
            .expect("bob queues the chat line for the active call");
        tokio::time::timeout(Duration::from_secs(10), call.park_a.wait_entered())
            .await
            .expect("alice's controller parks inside `message_received` once armed");
        call
    }

    fn finish(mut self) {
        self.shutdown_done = true;
        self.park_a.release();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                self.client_a.telepathy.shutdown().await;
                self.client_b.telepathy.shutdown().await;
            })
        });
    }

    fn states_a(&self) -> Vec<CallState> {
        call_state_snapshot(&self.call_states_a)
    }

    fn slot_a(&self) -> CallSlotState {
        self.client_a
            .telepathy
            .call_slot()
            .snapshot()
            .expect("call slot snapshot")
            .state
    }

    async fn wait_for_slot_idle_a(&self, who: &str) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            let state = self.slot_a();
            if state == CallSlotState::Idle {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "call-video-2-1: {who}'s call slot must be released after the hang-up; slot {state:?}"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
}

/// Finding `call-video-2-1`
/// (docs/findings/2026-12-18-network-race-audit/call-video-2.md#call-video-2-1).
///
/// Mechanism: `call_controller` awaits `callbacks.message_received(..)` inline
/// inside its `select!` loop. While the frontend answers that callback, the loop
/// reads neither the peer's `Goodbye` nor `end_call`/`stop_session`, so the call
/// slot stays `ActiveDirect` and no `CallEnded` is delivered.
///
/// Interleaving forced by the test:
/// 1. Alice and Bob reach `Connected`.
/// 2. Alice's `message_received` park is armed; Bob sends one chat line, and
///    Alice's controller enters the callback (observable via `entered`).
/// 3. Bob hangs up; his `end_call` returns once his own slot is released, so his
///    `Goodbye` is on the wire.
/// 4. Within a bounded window Alice must observe `CallEnded` and her slot must be
///    idle. On the current code neither happens: the loop is still parked on the
///    chat callback with the `Goodbye` unread behind it.
#[tokio::test(flavor = "multi_thread")]
async fn race_audit_call_video_parked_message_received_pins_call_controller() {
    init_test_tracing();
    let call = ParkedChatCall::enter("remote-hangup").await;

    // Bob hangs up. His own teardown completes and releases his slot, so his
    // `Goodbye` has been written; Alice's loop cannot read it while parked.
    tokio::time::timeout(Duration::from_secs(10), call.client_b.telepathy.end_call())
        .await
        .expect("bob's hang-up returns once his slot is released");

    // Bounded window for the terminal state the frontend needs.
    let window = Duration::from_secs(3);
    let deadline = tokio::time::Instant::now() + window;
    loop {
        if call.states_a().iter().any(is_call_ended) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "call-video-2-1: alice must observe CallEnded after bob hung up even while her \
             frontend stops answering message_received; observed {:?}, slot {:?}",
            call.states_a(),
            call.slot_a()
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    call.wait_for_slot_idle_a("alice").await;

    call.finish();
}

/// Finding `call-video-2-1`, local hang-up surface.
///
/// With Alice's controller parked on `message_received`, her own `end_call`
/// cannot be observed by the loop. `TelepathyHandle::end_call` bounds its own
/// wait with `END_CALL_SLOT_RELEASE_TIMEOUT` (5 s) and returns with the slot
/// still `ActiveDirect`: the user left the call screen, but every later call
/// fails with `CallAlreadyActive`. The test requires the slot to be idle once
/// `end_call` returns.
#[tokio::test(flavor = "multi_thread")]
async fn race_audit_call_video_parked_message_received_pins_end_call() {
    init_test_tracing();
    let call = ParkedChatCall::enter("local-hangup").await;

    // Alice hangs up herself. The permit is stored, but the loop that polls
    // `end_call_requested` is parked inside the chat callback.
    tokio::time::timeout(Duration::from_secs(20), call.client_a.telepathy.end_call())
        .await
        .expect("alice's end_call returns (bounded by END_CALL_SLOT_RELEASE_TIMEOUT)");

    // `end_call` returns as soon as `wait_for_release` sees the slot idle; a
    // slot still held here means the hang-up never reached the controller.
    call.wait_for_slot_idle_a("alice").await;

    call.finish();
}

/// Finding `room-media-1`.
///
/// Mechanism: `RoomController::run` releases every resource in
/// `cleanup_room_controller` (room generation cleared, call slot released) and only
/// then awaits `callbacks.call_state(CallEnded)` from the controller task itself.
/// `RoomJoins::join_controllers` awaits that task, so `TelepathyHandle::shutdown`
/// waits for the frontend to answer a terminal observation it no longer has any
/// reason to wait for. In Flutter `call_state` is a Dart future, and shutdown is
/// exactly when Dart may stop answering (see
/// docs/solutions/runtime-errors/manager-stopped-callback-pins-teardown-2026-12-01.md,
/// which fixed the same shape for `ManagerState::Stopped`).
///
/// Interleaving forced by this test:
/// 1. The room input task panics on its first read, which is a terminal outcome;
///    the controller cleans up and delivers `CallEnded`, which the harness parks.
/// 2. The precondition asserts the slot is already Idle (ownership is released).
/// 3. `shutdown()` runs on its own task with the callback still parked.
///
/// Expected: shutdown completes; the parked observation holds no resource.
/// Observed on current code: shutdown stays pending until the park is released.
#[tokio::test(flavor = "multi_thread")]
async fn race_audit_room_media_shutdown_pinned_by_parked_room_call_ended() {
    init_test_tracing();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let call_ended_park = CallEndedPark::new();
    let host = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new());
    host.panic_input.store(true, Ordering::Relaxed);
    let client = Arc::new(
        build_client_with_call_ended_park(
            shared_relay_map(),
            SecretKey::generate(),
            vec![],
            &CodecConfig::new(true, true, 5.0),
            host,
            call_states.clone(),
            call_ended_park.clone(),
        )
        .await,
    );

    // Step 1: a terminal room outcome whose CallEnded delivery is parked.
    timeout(Duration::from_secs(15), client.telepathy.join_room(vec![]))
        .await
        .expect("join_room must return while CallEnded is parked")
        .expect("join_room result");
    timeout(
        Duration::from_secs(15),
        call_ended_park.wait_for_call_ended(),
    )
    .await
    .expect("the controller must reach its terminal CallEnded delivery");

    // Step 2: backend ownership is fully released before the parked observation.
    wait_for_slot_idle(&client, "none").await;
    assert!(
        client.telepathy.current_room_generation().await.is_none(),
        "precondition: the room generation must already be cleared"
    );

    // Step 3: shutdown must not wait for the parked observation.
    let shutdown = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.telepathy.shutdown().await })
    };
    let outcome = timeout(Duration::from_secs(8), shutdown).await;
    let pinned = outcome.is_err();
    // Let the parked callback finish so the test can tear down either way.
    call_ended_park.release();
    if let Ok(joined) = outcome {
        let _ = joined;
    }
    assert!(
        !pinned,
        "room-media-1: shutdown() must complete while a room controller is parked in its \
         terminal CallEnded delivery (slot already Idle and room generation cleared); \
         observed: shutdown still pending after 8 s until the callback was released"
    );
    // The harness records a parked callback only once it is released and the
    // delivery task resumes, so wait (bounded) for the record to show up.
    let recorded = timeout(Duration::from_secs(5), async {
        loop {
            if call_state_snapshot(&call_states)
                .iter()
                .any(|state| matches!(state, CallState::CallEnded(_, _)))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(
        recorded.is_ok(),
        "sanity: the parked observation was the terminal CallEnded; states={:?}",
        call_state_snapshot(&call_states)
    );
}

/// session-3: Session workers await frontend callbacks inline (`CallEnded` in
/// `call_handshake`, `Inactive` in `emit_inactive`) and the manager drain joins
/// every session worker before it closes the directory and endpoint. A
/// frontend that stops answering `call_state` therefore pins `shutdown()`:
/// the backend's own teardown never completes, the endpoint stays open and the
/// Dart `shutdown` future never resolves — the invariant the `Stopped` fix
/// (state_lifecycle-1) established for manager callbacks, broken on the session
/// worker path.
#[tokio::test(flavor = "multi_thread")]
async fn race_audit_session_shutdown_waits_for_parked_call_ended_callback() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("audit-shutdown-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("audit-shutdown-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_b = contact_b.get_peer_id();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let call_ended_park_a = CallEndedPark::new();

    let client_a = build_client_with_call_ended_park(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        mock_host(),
        call_states_a.clone(),
        call_ended_park_a.clone(),
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        mock_host(),
        call_states_b.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("client_a starts the call");
    wait_for_connected(&call_states_a, "audit shutdown: caller connected").await;

    // B hangs up: A's controller exits, the slot is released, and the terminal
    // `CallEnded` callback parks inside A's session worker.
    tokio::time::timeout(Duration::from_secs(15), client_b.telepathy.end_call())
        .await
        .expect("client_b end_call returns");
    tokio::time::timeout(
        Duration::from_secs(15),
        call_ended_park_a.wait_for_call_ended(),
    )
    .await
    .expect("client_a must reach the parked CallEnded callback");
    wait_for_slot_idle(&client_a, &peer_b.to_string()).await;
    assert_call_slot_idle(
        &client_a,
        "precondition: the slot is released while the CallEnded callback is parked",
    );

    // Expected: `shutdown()` completes without the frontend answering.
    // Observed: the manager drain joins the session worker, which is parked in
    // the callback, so `shutdown()` never returns.
    let shutdown_a = client_a.telepathy.shutdown();
    tokio::pin!(shutdown_a);
    let completed_within_bound = tokio::time::timeout(Duration::from_secs(5), &mut shutdown_a)
        .await
        .is_ok();
    // Let the parked callback go so a pinned shutdown can finish for cleanup
    // (a future that already completed must not be polled again).
    call_ended_park_a.release();
    let completed_after_release = if completed_within_bound {
        None
    } else {
        Some(
            tokio::time::timeout(Duration::from_secs(15), &mut shutdown_a)
                .await
                .is_ok(),
        )
    };
    client_b.telepathy.shutdown().await;

    assert!(
        completed_within_bound,
        "session-3: shutdown() waited on the parked CallEnded callback instead of completing \
         (the manager drain joins session workers, and the worker delivers call_state inline); \
         shutdown must not depend on the frontend answering; it did complete after the callback \
         was released: {completed_after_release:?}"
    );
}
