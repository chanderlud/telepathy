//! Race-hunt reproductions: call_negotiation scope.
//! See docs/findings/2026-12-01-core-race-hunt/call_negotiation.md

use super::common;
use super::common::{
    ClientHarness, DEFAULT_SAMPLE_RATE, PendingAcceptProbe, TwoClientShutdownGuard,
    assert_call_slot_idle, build_client, build_client_with_accept_probe, call_state_snapshot,
    init_test_tracing, log_lines_containing, shared_relay_map, wait_for_connected,
    wait_for_log_line, wait_for_log_line_count, wait_for_sessions,
};
use iroh::{RelayMap, SecretKey};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{AudioHost, MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::internal::callbacks::{MockCoreCallbacks, MockCoreStatisticsCallback};
use telepathy_core::internal::state::{CallSlotState, SessionState};
use telepathy_core::overlay::Overlay;
use telepathy_core::types::Contact;
use telepathy_core::types::{CallState, CodecConfig, NetworkConfig, ScreenshareConfig};
use tokio::sync::Notify;

/// Parks a callback observation once armed (statistics `post` or chat `message_received`).
///
/// As a statistics park: `statistics_collector` awaits `post(...)` inside its `update_interval` select arm, so a
/// parked `post` keeps the collector task alive after `stop_io` is cancelled. `call()` then
/// blocks on `statistics_handle.await` during teardown, *after* `call_controller` has
/// returned and *before* `call_handshake` releases the call slot. That is the window in
/// which the slot is still `ActiveDirect` but nobody polls `SessionState::end_call` anymore.
///
/// As a chat park: `call_controller` awaits `message_received` inline in its loop, so a
/// parked chat delivery keeps the controller from reading the control stream or polling
/// `end_call` until the park is released.
#[derive(Clone, Default)]
struct CallbackPark {
    armed: Arc<AtomicBool>,
    entered: Arc<AtomicUsize>,
    entered_notify: Arc<Notify>,
    released: Arc<AtomicBool>,
    released_notify: Arc<Notify>,
}

impl CallbackPark {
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

/// Minimal callback mock for the client whose call teardown must be parked: every
/// observation resolves immediately except `statistics_callback().post` and
/// `message_received` once their park is armed. Mirrors `construct_mock_callbacks` in
/// `common.rs` minus the probes this module does not need (the shared constructor has no
/// control point for `post` or chat delivery).
fn stats_parked_callbacks(
    contacts: Vec<Contact>,
    call_states: Arc<Mutex<Vec<CallState>>>,
    park: CallbackPark,
    chat_park: CallbackPark,
    accept_handle: fn() -> tokio::task::JoinHandle<bool>,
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
        .returning(move |_, _, _| accept_handle());

    mock.expect_call_state().returning(move |state| {
        let call_states = call_states.clone();
        Box::pin(async move {
            call_states.lock().unwrap().push(state);
        })
    });

    mock.expect_message_received().returning(move |_| {
        let chat_park = chat_park.clone();
        Box::pin(async move {
            if chat_park.armed.load(Relaxed) {
                chat_park.wait_released().await;
            }
        })
    });

    mock.expect_statistics_callback().returning(move || {
        let park = park.clone();
        let mut mock = MockCoreStatisticsCallback::new();
        mock.expect_post().returning(move |_| {
            let park = park.clone();
            Box::pin(async move {
                if park.armed.load(Relaxed) {
                    park.wait_released().await;
                }
            })
        });
        mock
    });

    mock
}

#[allow(clippy::too_many_arguments)]
async fn build_client_with_stats_park<H>(
    relay_map: &RelayMap,
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    host: H,
    call_states: Arc<Mutex<Vec<CallState>>>,
    park: CallbackPark,
    chat_park: CallbackPark,
    accept_handle: fn() -> tokio::task::JoinHandle<bool>,
) -> ClientHarness<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let network_config = NetworkConfig::mock(
        0,
        relay_map,
        None,
        None,
        None,
        Some(common::shared_address_lookup().clone()),
    );
    let mock = stats_parked_callbacks(contacts, call_states, park, chat_park, accept_handle);
    let mut telepathy: common::MockTelepathyHandle<H> = TelepathyHandle::new(
        host,
        &network_config,
        &ScreenshareConfig::default(),
        &Overlay::default(),
        codec_config,
        mock,
    );
    *telepathy.inner.core_state.identity.write().await = Some(identity);
    telepathy.start_manager().await;
    telepathy.inner.core_state.manager_active.notified().await;

    ClientHarness {
        telepathy,
        is_active: Arc::new(AtomicBool::new(false)),
        contact_lookup_probe: Default::default(),
        session_status_probe: Default::default(),
    }
}

fn mock_host() -> MockAudioHost<MockAudioInput, MockAudioOutput> {
    MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    )
}

fn auto_accept_prompt() -> tokio::task::JoinHandle<bool> {
    tokio::spawn(async { true })
}

/// Panics when polled, so the spawned prompt task dies with a `JoinError`.
fn prompt_task_crash() -> bool {
    panic!("platform accept prompt task crashed")
}

/// A platform prompt task that dies before answering: awaiting the handle
/// yields `Err(JoinError)` inside `negotiate_incoming_call`'s accept branch.
fn crashing_accept_prompt() -> tokio::task::JoinHandle<bool> {
    tokio::spawn(async { prompt_task_crash() })
}

/// Polls the authoritative call-state transcript (the same bounded poll the harness
/// `wait_for_connected` uses; the transcript has no notification channel) for a state
/// recorded at or after `baseline` that satisfies `predicate`. Returns its index.
async fn wait_for_call_state_after(
    call_states: &Arc<Mutex<Vec<CallState>>>,
    baseline: usize,
    predicate: impl Fn(&CallState) -> bool,
    within: Duration,
    label: &str,
) -> usize {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let states = call_state_snapshot(call_states);
        if let Some(offset) = states.iter().skip(baseline).position(&predicate) {
            return baseline + offset;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {label}; states recorded since the baseline: {:?}",
            &states[baseline.min(states.len())..]
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn is_connected(state: &CallState) -> bool {
    matches!(state, CallState::Connected)
}

fn is_call_ended(state: &CallState) -> bool {
    matches!(state, CallState::CallEnded(..))
}

/// Finding `call_negotiation-1`
/// (docs/findings/2026-12-01-core-race-hunt/call_negotiation.md#call_negotiation-1).
///
/// Mechanism: `SessionState::end_call` is a `Notify` whose permit outlives the call it
/// was raised for. `TelepathyHandle::end_call` snapshots the slot, calls
/// `session_state.end_call.notify_one()` and waits for the slot release. The only
/// consumers of that permit are `negotiate_outgoing_call` (while awaiting `HelloAck`),
/// `handle_outgoing_hello_response` (while holding a `HelloAck`) and `call_controller`
/// (while the call is running). Between `call_controller` returning and
/// `call_handshake` releasing the slot, `call()` joins video/audio/statistics with the
/// slot still `ActiveDirect`; an `end_call` in that window stores a permit nobody
/// drains, and the next call on the same session is torn down by it: the negotiation
/// selects `end_call.notified()` before any `HelloAck`, or `call_controller` delivers
/// `Connected` against the stale permit and returns `Silent`. Either way the caller's
/// frontend gets no `CallEnded` and no `Connected` for the new call.
///
/// Interleaving forced by the test:
/// 1. Alice calls Bob; Bob accepts; both reach `Connected`.
/// 2. Alice's statistics collector is parked inside `post`, so her call teardown will
///    block on `statistics_handle` after the controller exits.
/// 3. Bob hangs up. Alice's `call_controller` logs `call_controller_result` and
///    returns; her slot is asserted still `ActiveDirect`.
/// 4. Alice presses hang-up too: `end_call` is polled once (`timeout(Duration::ZERO)`)
///    so its synchronous prefix runs — `end_call.notify_one()` latches the permit — and
///    it is confirmed pending on `wait_for_release`.
/// 5. The park is released; the first call's teardown completes (`CallEnded`, slot
///    idle) and `end_call` returns.
/// 6. Alice calls Bob again on the same session; Bob's second prompt is accepted.
///
/// Fails on current code at `wait_for_call_state_after(&call_states_a, .., is_connected,
/// ..)`: the caller never reaches `Connected` (her transcript after the baseline is
/// empty); Bob is prompted, may see `Connected`, and then gets the stale-permit goodbye.
///
/// Fix direction: bind the hang-up signal to one call. Either drain the `end_call`
/// permit when a call starts (in `call_handshake` before `call()` / at the top of
/// `negotiate_outgoing_call`, like `discard_stale_room_start_call`), or replace the
/// `Notify` with a per-call token the controller polls and `end_call` resolves against
/// the slot generation it snapshotted.
#[tokio::test(flavor = "multi_thread")]
async fn race_call_negotiation_end_call_during_remote_hangup_teardown_ends_next_call_silently() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("race-call-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("race-call-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_b = PendingAcceptProbe::default();
    let stats_park_a = CallbackPark::default();

    let client_a = build_client_with_stats_park(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        mock_host(),
        call_states_a.clone(),
        stats_park_a.clone(),
        CallbackPark::default(),
        auto_accept_prompt,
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

    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    // First call: both sides connect.
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice starts the first call");
    accept_probe_b.wait_opened().await;
    accept_probe_b.accept();
    wait_for_connected(&call_states_a, "alice connects").await;
    wait_for_connected(&call_states_b, "bob connects").await;

    // Park Alice's statistics collector inside `post` so her call teardown blocks
    // on `statistics_handle` after the controller has exited.
    stats_park_a.arm();
    tokio::time::timeout(Duration::from_secs(10), stats_park_a.wait_entered())
        .await
        .expect("alice's statistics collector parks inside `post` once armed");

    // Bob hangs up. Alice's controller observes the goodbye and returns; her
    // teardown then parks on the statistics join with the slot still held.
    client_b.telepathy.end_call().await;
    wait_for_log_line(
        &["call_controller_result"],
        "alice's call controller exits on bob's goodbye",
    )
    .await;
    let owner = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("call slot snapshot should succeed");
    assert_eq!(
        owner.state,
        CallSlotState::ActiveDirect,
        "precondition: alice's slot is still held while her call teardown is parked"
    );

    // Alice hangs up at the same moment. The first poll runs `end_call`'s synchronous
    // prefix (`end_call.notify_one()` latches a permit nobody polls anymore) and must
    // then block on `wait_for_release`, since the slot is still `ActiveDirect`.
    let mut end_call_a = Box::pin(client_a.telepathy.end_call());
    assert!(
        tokio::time::timeout(Duration::ZERO, end_call_a.as_mut())
            .await
            .is_err(),
        "precondition: end_call must block while the parked call still owns the slot"
    );

    // Let the first call finish tearing down: CallEnded, slot idle, end_call returns.
    stats_park_a.release();
    tokio::time::timeout(Duration::from_secs(10), end_call_a)
        .await
        .expect("end_call returns once the parked call releases the slot");
    wait_for_call_state_after(
        &call_states_a,
        0,
        is_call_ended,
        Duration::from_secs(10),
        "alice observes the end of the call bob hung up",
    )
    .await;

    // Second call on the very same session: the stale permit must not end it.
    let baseline_a = call_state_snapshot(&call_states_a).len();
    let baseline_b = call_state_snapshot(&call_states_b).len();
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice starts the second call on the same session");
    accept_probe_b.wait_opened_count(2).await;
    accept_probe_b.accept();

    wait_for_call_state_after(
        &call_states_a,
        baseline_a,
        is_connected,
        Duration::from_secs(10),
        "alice must reach Connected on the call after the double hang-up \
         (a stale end_call permit from the previous call must not end it silently)",
    )
    .await;
    wait_for_call_state_after(
        &call_states_b,
        baseline_b,
        is_connected,
        Duration::from_secs(10),
        "bob must reach Connected on the second call",
    )
    .await;

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// Finding `call_negotiation-3`
/// (docs/findings/2026-12-01-core-race-hunt/call_negotiation.md#call_negotiation-3).
///
/// Mechanism: in `negotiate_incoming_call` the accepted branch starts with
/// `if !accept_result?` while `pending_slot` still owns the `PendingIncoming`
/// generation. The accept handle is a `JoinHandle<bool>`, so a platform prompt
/// task that dies surfaces as `Err(JoinError)`, and the `?` returns from the
/// negotiation with the slot still held and nothing parked in the transfer
/// registry. `PendingDirectCallSlot` has no `Drop`, and `session_outer`'s error
/// path only releases `ActiveDirect`/`PendingOutgoing`; a `JoinError` is not
/// session-critical, so the session logs `session_error_recoverable` and keeps
/// running with a call slot nobody owns. Every later `join_room`/`start_call` on
/// this client fails with `CallAlreadyActive` until the session ends.
///
/// Interleaving forced by the test:
/// 1. Alice calls Bob. Bob's `get_accept_handle` returns a task that panics on
///    its first poll, so `guard.handle_mut()` resolves to `Err(JoinError)`.
/// 2. The test waits for Bob's session to settle (`session_error_recoverable`)
///    and asserts the call slot is idle.
///
/// Fails on current code at `assert_call_slot_idle(&client_b, ..)`: the slot is
/// still `PendingIncoming` with `direct_peer = Alice` after the prompt died.
///
/// Fix direction: release the pending generation before propagating a prompt
/// error — match on `accept_result` and run `release_pending` (plus the prompt
/// guard drop) in the `Err` arm — or give `PendingDirectCallSlot` a `Drop` that
/// releases when the session is absent, as `AcceptPromptGuard` already does for
/// the prompt itself.
#[tokio::test(flavor = "multi_thread")]
async fn race_call_negotiation_crashed_accept_prompt_leaks_pending_incoming_slot() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("race-crash-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("race-crash-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        mock_host(),
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client_with_stats_park(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        mock_host(),
        call_states_b.clone(),
        CallbackPark::default(),
        CallbackPark::default(),
        crashing_accept_prompt,
    )
    .await;
    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice starts the call");
    // Bob's prompt task panics on its first poll; the JoinError leaves the
    // negotiation through `accept_result?` and the session loop classifies it.
    wait_for_log_line(
        &["session_error_recoverable"],
        "bob's session treats the crashed prompt as a recoverable error",
    )
    .await;

    assert_call_slot_idle(
        &client_b,
        "a crashed accept prompt must not leave the PendingIncoming slot owned by nobody",
    );

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// Finding `call_negotiation-2`
/// (docs/findings/2026-12-01-core-race-hunt/call_negotiation.md#call_negotiation-2).
///
/// Mechanism: same latched `SessionState::end_call` permit as `call_negotiation-1`,
/// raised through the public API while an incoming offer is prompting.
/// `TelepathyHandle::end_call` accepts a `PendingIncoming` owner and notified
/// `session_state.end_call`, but the accept-prompt select in `negotiate_incoming_call`
/// never polled `end_call`: the hang-up was ignored (`end_call` blocked for its full
/// release timeout with the prompt still ringing), the permit stayed latched, and the
/// call the user accepted next was torn down by it with no `Connected` and no
/// `CallEnded` on the callee.
///
/// Contract pinned here: `end_call` while an offer rings declines it — the prompt
/// closes, the caller is rejected, the slot is free when `end_call` returns — and leaves
/// nothing behind that could end the next call on the same session.
///
/// Interleaving forced by the test:
/// 1. Alice calls Bob; Bob's accept prompt opens.
/// 2. Bob calls `end_call`; it must return well inside its 5 s release timeout, with the
///    prompt cancelled, Bob's slot idle and Alice told the call ended.
/// 3. Alice calls Bob again on the same session and Bob accepts: both must connect.
///
/// On the pre-fix code `end_call` only returned through its timeout, the prompt was
/// never cancelled, and the accepted call never reached `Connected` on Bob's side.
#[tokio::test(flavor = "multi_thread")]
async fn race_call_negotiation_end_call_during_accept_prompt_ends_accepted_call_silently() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("race-prompt-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("race-prompt-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_b = PendingAcceptProbe::default();

    let client_a = build_client_with_accept_probe(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        mock_host(),
        call_states_a.clone(),
        PendingAcceptProbe::default(),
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

    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice starts the call");
    accept_probe_b.wait_opened().await;

    // Bob hangs up on the ringing offer through the public API. It must decline the
    // offer instead of waiting out END_CALL_SLOT_RELEASE_TIMEOUT (5 s) on a prompt
    // nobody closes.
    tokio::time::timeout(Duration::from_secs(3), client_b.telepathy.end_call())
        .await
        .expect("end_call on a ringing offer must decline it and return once the slot is free");
    assert_call_slot_idle(
        &client_b,
        "bob's pending slot must be released when end_call returns",
    );
    // The prompt is closed right after the release (release before notify), and the
    // platform prompt task records it asynchronously.
    tokio::time::timeout(Duration::from_secs(5), accept_probe_b.wait_cancelled())
        .await
        .expect("end_call while the offer rings must close bob's accept prompt");
    wait_for_call_state_after(
        &call_states_a,
        0,
        is_call_ended,
        Duration::from_secs(10),
        "alice must learn that bob declined the offer",
    )
    .await;

    // Second call on the very same session: nothing the hang-up raised may end it.
    let baseline_a = call_state_snapshot(&call_states_a).len();
    let baseline_b = call_state_snapshot(&call_states_b).len();
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice calls bob again on the same session");
    accept_probe_b.wait_opened_count(2).await;
    accept_probe_b.accept();

    wait_for_call_state_after(
        &call_states_b,
        baseline_b,
        is_connected,
        Duration::from_secs(10),
        "bob must reach Connected after accepting \
         (the end_call he pressed on the earlier offer must not end the accepted call)",
    )
    .await;
    wait_for_call_state_after(
        &call_states_a,
        baseline_a,
        is_connected,
        Duration::from_secs(10),
        "alice must reach Connected on the call bob accepted",
    )
    .await;

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// Finding `call_negotiation-4`
/// (docs/findings/2026-12-01-core-race-hunt/call_negotiation.md#call_negotiation-4).
///
/// Mechanism: `start_call` acquires the `PendingOutgoing` slot and notifies the session
/// that is current under the map read lock. When a dial collision installs a replacement
/// before that session polls the permit, the replaced session still runs
/// `negotiate_outgoing_call`, `acquire_outgoing_call_slot` answers `StaleSession`, and the
/// stale session reported `CallEnded("A call is already active")` even though the
/// replacement re-arms the same pending call (`session_rearmed_pending_outgoing`) and
/// connects it.
///
/// The collision install is synchronous, so the test reproduces the state it leaves
/// behind directly: it swaps Alice's map entry for Bob to a fresh `SessionState` (the
/// replacement, as `session_lifecycle` does for stale-Hello coverage), holds the
/// pending outgoing slot the way `start_call` does, and hands the `start_call` permit to
/// the replaced session. Once that session has skipped the call, the real session is
/// restored as the replacement and re-armed exactly like `session_outer` does, and the call
/// must connect with no `CallEnded` before it.
#[tokio::test(flavor = "multi_thread")]
async fn race_call_negotiation_stale_session_start_call_reports_spurious_already_active() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("Amélie Durand".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("Bartholomew Okafor".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_b = contact_b.get_peer_id();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        mock_host(),
        call_states_a.clone(),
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
    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    // A collision winner has been installed for Bob; the session it replaces has not
    // been torn down yet.
    let replaced = {
        let mut states = client_a.telepathy.inner.session_states.write().await;
        let replaced = states
            .get(&peer_b)
            .cloned()
            .expect("alice has a session for bob");
        states.insert(peer_b, Arc::new(SessionState::new_for_test()));
        replaced
    };

    // `start_call` acquired the pending outgoing slot and notified the session that was
    // current a moment earlier.
    let call_slot = &client_a.telepathy.inner.core_state.call_slot;
    assert!(
        call_slot
            .try_acquire(CallSlotState::PendingOutgoing, Some(peer_b))
            .expect("call slot acquire"),
        "precondition: alice's slot is idle before the call"
    );
    replaced.start_call.notify_one();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while log_lines_containing(&["outgoing_call_left_to_replacement"]).is_empty()
        && log_lines_containing(&["outgoing_call_skipped_stale_session"]).is_empty()
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the replaced session never consumed the start_call permit"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // The replacement takes over: it is the current session and re-arms the pending
    // outgoing call, as `session_outer` does on start.
    client_a
        .telepathy
        .inner
        .session_states
        .write()
        .await
        .insert(peer_b, Arc::clone(&replaced));
    replaced.start_call.notify_one();

    let connected = wait_for_call_state_after(
        &call_states_a,
        0,
        is_connected,
        Duration::from_secs(10),
        "alice connects the call the replacement re-armed",
    )
    .await;
    let before_connected = call_state_snapshot(&call_states_a)[..connected].to_vec();
    assert!(
        !before_connected.iter().any(is_call_ended),
        "the replaced session reported the call it handed to its replacement as ended: \
         {before_connected:?}"
    );

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// Finding `call_negotiation-5`
/// (docs/findings/2026-12-01-core-race-hunt/call_negotiation.md#call_negotiation-5).
///
/// Mechanism: in a double hang-up both `call_controller`s exit on their own `end_call`
/// and each writes a plain `Goodbye`. The goodbyes cross, so neither controller reads the
/// peer's; each lands on the peer's session after its call is over. On the callee side it
/// is harmless: the caller's goodbye precedes its next `Hello` on the stream, so the idle
/// session reads it first and ignores it. The caller's next `Hello`, however, is not
/// ordered against the peer's goodbye: when the caller redials before reading it, the
/// stale goodbye is the first message `negotiate_outgoing_call` sees and
/// `handle_outgoing_hello_response` ends the new call with "did not accept". The callee,
/// which never sent a goodbye for the new offer, accepts it and connects alone; the
/// caller drops its `HelloAck` as `session_message_unexpected`, so the callee stays on
/// a call nobody else is in (system test `test_call_double_hang_up_then_next_call_connects`).
///
/// Interleaving forced by the test:
/// 1. Alice calls Bob; Bob auto-accepts; both reach `Connected`.
/// 2. Bob's chat delivery is parked and Alice sends a chat, so Bob's `call_controller`
///    sits inside `message_received`: it reads nothing and polls nothing.
/// 3. Bob hangs up: his `end_call` latches a permit for the live call and blocks on the
///    slot release.
/// 4. Alice hangs up: her controller writes a goodbye (unread by Bob's parked controller)
///    and releases her slot. She redials at once; her negotiation sends `Hello` and waits
///    for `HelloAck` (`outgoing_negotiation_waiting_hello_ack`).
/// 5. Bob's park is released. His controller's biased select takes the hang-up before the
///    queued goodbye and writes its own goodbye, which reaches Alice's waiting negotiation.
///    Bob's idle session then reads Alice's goodbye (ignored) and her new `Hello`.
///
/// Invariant: the call placed after the double hang-up connects on both sides; it must
/// never leave one side `Connected` while the other ended it.
#[tokio::test(flavor = "multi_thread")]
async fn race_call_negotiation_crossing_hang_up_goodbye_ends_next_call_on_one_side_only() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let peer_b = key_b.public().to_string();
    let contact_a = Contact::new("Amélie Durand".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b =
        Contact::new("Bartholomew Okafor".to_string(), peer_b.clone()).expect("contact b invalid");

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let chat_park_b = CallbackPark::default();

    let client_a = build_client_with_stats_park(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        mock_host(),
        call_states_a.clone(),
        CallbackPark::default(),
        CallbackPark::default(),
        auto_accept_prompt,
    )
    .await;
    let client_b = build_client_with_stats_park(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        mock_host(),
        call_states_b.clone(),
        CallbackPark::default(),
        chat_park_b.clone(),
        auto_accept_prompt,
    )
    .await;
    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    // First call: both sides connect.
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice starts the first call");
    wait_for_connected(&call_states_a, "alice connects the first call").await;
    wait_for_connected(&call_states_b, "bob connects the first call").await;

    // Park Bob's controller inside the chat delivery so it stops reading the stream.
    chat_park_b.arm();
    let mut chat = client_a.telepathy.build_chat(
        &contact_b,
        "On raccroche tous les deux ? 📞".to_string(),
        vec![],
    );
    client_a
        .telepathy
        .send_chat(&mut chat)
        .await
        .expect("alice's chat goes out on the live call");
    tokio::time::timeout(Duration::from_secs(10), chat_park_b.wait_entered())
        .await
        .expect("bob's controller parks inside message_received once the chat arrives");

    // Bob hangs up: the first poll latches the hang-up for his live call, which cannot be
    // observed until the controller leaves the parked chat delivery.
    let mut end_call_b = Box::pin(client_b.telepathy.end_call());
    assert!(
        tokio::time::timeout(Duration::ZERO, end_call_b.as_mut())
            .await
            .is_err(),
        "precondition: bob's end_call blocks while his parked controller holds the slot"
    );

    // Alice hangs up at the same moment and redials straight away.
    tokio::time::timeout(Duration::from_secs(10), client_a.telepathy.end_call())
        .await
        .expect("alice's end_call returns once her controller releases the slot");
    assert_call_slot_idle(&client_a, "alice's slot is free after her hang-up");
    let baseline_a = call_state_snapshot(&call_states_a).len();
    let baseline_b = call_state_snapshot(&call_states_b).len();
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice redials bob on the same session");
    wait_for_log_line_count(
        &["outgoing_negotiation_waiting_hello_ack", &peer_b],
        2,
        "alice's second Hello is on the wire",
    )
    .await;
    assert_eq!(
        client_b.telepathy.inner.core_state.call_slot.current(),
        CallSlotState::ActiveDirect,
        "precondition: bob is still in the first call, so his goodbye has not been written"
    );

    // Bob's controller resumes: it writes its hang-up goodbye into Alice's negotiation.
    chat_park_b.release();
    tokio::time::timeout(Duration::from_secs(10), end_call_b)
        .await
        .expect("bob's end_call returns once his first call releases the slot");

    let first_a = wait_for_call_state_after(
        &call_states_a,
        baseline_a,
        |state| is_connected(state) || is_call_ended(state),
        Duration::from_secs(15),
        "alice settles the call she placed after the double hang-up",
    )
    .await;
    let settled_a = call_state_snapshot(&call_states_a)[first_a].clone();
    let first_b = wait_for_call_state_after(
        &call_states_b,
        baseline_b,
        |state| is_connected(state) || is_call_ended(state),
        Duration::from_secs(15),
        "bob settles the call alice placed after the double hang-up",
    )
    .await;
    let settled_b = call_state_snapshot(&call_states_b)[first_b].clone();
    assert!(
        is_connected(&settled_a) && is_connected(&settled_b),
        "the call placed after a double hang-up must connect on both sides; bob's goodbye for \
         the previous call must not end it (alice: {settled_a:?}, bob: {settled_b:?})"
    );
    assert_eq!(
        log_lines_containing(&["stale_call_goodbye_ignored", &peer_b]).len(),
        1,
        "the interleaving must deliver bob's previous-call goodbye into alice's negotiation"
    );

    // The connected call is real on both ends: a hang-up reaches the other side.
    client_a.telepathy.end_call().await;
    wait_for_call_state_after(
        &call_states_b,
        first_b + 1,
        is_call_ended,
        Duration::from_secs(10),
        "bob observes alice ending the second call",
    )
    .await;
    assert_call_slot_idle(&client_a, "alice's slot is free after the second call");
    assert_call_slot_idle(&client_b, "bob's slot is free after the second call");

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
