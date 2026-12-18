//! Network race audit, second wave: call-video scope.
//! See docs/findings/2026-12-18-network-race-audit/call-video-2.md

use super::common;
use super::common::{
    ClientHarness, DEFAULT_SAMPLE_RATE, PendingAcceptProbe, build_client_with_accept_probe,
    call_state_snapshot, init_test_tracing, shared_relay_map, start_ready_manager,
    wait_for_connected, wait_for_sessions,
};
use iroh::{RelayMap, SecretKey};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::internal::callbacks::MockCoreCallbacks;
use telepathy_core::overlay::Overlay;
use telepathy_core::types::Contact;
use telepathy_core::types::{CallState, CodecConfig, NetworkConfig, ScreenshareConfig};
use tokio::sync::Notify;

/// Parks the `message_received` observation once armed. `call_controller` awaits
/// that callback inline in its `select!` loop, so a parked chat delivery keeps the
/// loop from reading the peer's `Goodbye` or observing `end_call` and
/// `stop_session`; the call slot stays `ActiveDirect` until the frontend answers.
#[derive(Clone, Default)]
struct MessageReceivedPark {
    armed: Arc<AtomicBool>,
    entered: Arc<AtomicUsize>,
    entered_notify: Arc<Notify>,
    released: Arc<AtomicBool>,
    released_notify: Arc<Notify>,
}

impl MessageReceivedPark {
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
}

/// Every observation resolves immediately except `message_received` once the
/// park is armed. Mirrors `construct_mock_callbacks` in `common.rs`, which has no
/// control point for chat delivery.
fn message_parked_callbacks(
    contacts: Vec<Contact>,
    call_states: Arc<Mutex<Vec<CallState>>>,
    park: MessageReceivedPark,
) -> MockCoreCallbacks {
    let mut mock = MockCoreCallbacks::new();
    let lookup_contacts = contacts.clone();

    mock.expect_session_status()
        .returning(|_, _| Box::pin(async {}));
    mock.expect_manager_state()
        .times(..)
        .returning(|_| Box::pin(async {}));
    mock.expect_get_contacts().returning(move || {
        let contacts = contacts.clone();
        Box::pin(async move { contacts })
    });
    mock.expect_get_contact()
        .returning(move |peer_id: Vec<u8>| {
            let contacts = lookup_contacts.clone();
            Box::pin(async move {
                contacts
                    .iter()
                    .find(|contact| contact.get_peer_id().as_bytes() == peer_id.as_slice())
                    .cloned()
            })
        });
    mock.expect_video_lifecycle()
        .times(..)
        .returning(|_| Box::pin(async {}));
    mock.expect_get_accept_handle()
        .returning(|_, _, _| tokio::spawn(async { true }));
    mock.expect_statistics_callback().returning(|| {
        let mut statistics = telepathy_core::internal::callbacks::MockCoreStatisticsCallback::new();
        statistics.expect_post().returning(|_| Box::pin(async {}));
        statistics
    });
    mock.expect_call_state().returning(move |state| {
        let call_states = call_states.clone();
        Box::pin(async move {
            call_states.lock().unwrap().push(state);
        })
    });
    mock.expect_message_received().returning(move |_| {
        let park = park.clone();
        Box::pin(async move {
            if park.armed.load(Relaxed) {
                park.wait_released().await;
            }
        })
    });

    mock
}

fn mock_host() -> MockAudioHost<MockAudioInput, MockAudioOutput> {
    MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    )
}

async fn build_client_with_message_park(
    relay_map: &RelayMap,
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    call_states: Arc<Mutex<Vec<CallState>>>,
    park: MessageReceivedPark,
) -> ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>> {
    let network_config = NetworkConfig::mock(
        0,
        relay_map,
        None,
        None,
        None,
        Some(common::shared_address_lookup().clone()),
    );
    let mock = message_parked_callbacks(contacts, call_states, park);
    let mut telepathy: common::MockTelepathyHandle<_> = TelepathyHandle::new(
        mock_host(),
        &network_config,
        &ScreenshareConfig::default(),
        &Overlay::default(),
        codec_config,
        mock,
    );
    start_ready_manager(&mut telepathy, &identity).await;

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
    park_a: MessageReceivedPark,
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
        let park_a = MessageReceivedPark::default();

        let client_a = build_client_with_message_park(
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
