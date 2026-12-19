//! Race-hunt reproductions: call_negotiation scope.
//! See docs/findings/2026-12-01-core-race-hunt/call_negotiation.md

use super::common;
use super::common::{
    CallbackCapturingAudioHost, ClientHarness, DEFAULT_SAMPLE_RATE, ManagerLifecycle,
    OutputOpenGate, PendingAcceptProbe, StreamErrorProbe, TwoClientShutdownGuard,
    assert_call_slot_idle, build_client, build_client_with_accept_probe,
    build_client_with_lookup_contacts, build_client_with_options_and_initial_contacts,
    call_state_snapshot, init_test_tracing, log_lines_containing, shared_relay_map,
    start_ready_manager, wait_for_connected, wait_for_initial_sessions, wait_for_log_line,
    wait_for_log_line_count, wait_for_sessions, wait_for_stable_session_pair,
};
use super::scripted_peer::{ScriptedFrame, ScriptedPeer};
use iroh::{RelayMap, SecretKey};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{AudioHost, MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::internal::callbacks::{MockCoreCallbacks, MockCoreStatisticsCallback};
use telepathy_core::overlay::Overlay;
use telepathy_core::types::Contact;
use telepathy_core::types::{
    CallState, CodecConfig, NetworkConfig, ScreenshareConfig, SessionStatus,
};

/// Minimal callback mock whose accept prompt is `accept_handle`: every observation
/// resolves immediately. Mirrors `construct_mock_callbacks` in `common.rs` minus the
/// probes this module does not need (the shared constructor has no control point for
/// the prompt task).
fn callbacks_with_accept_handle(
    contacts: Vec<Contact>,
    call_states: Arc<Mutex<Vec<CallState>>>,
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

    mock.expect_message_received()
        .returning(|_| Box::pin(async {}));

    mock.expect_statistics_callback().returning(|| {
        let mut mock = MockCoreStatisticsCallback::new();
        mock.expect_post().returning(|_| Box::pin(async {}));
        mock
    });

    mock
}

#[allow(clippy::too_many_arguments)]
async fn build_client_with_accept_handle<H>(
    relay_map: &RelayMap,
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    host: H,
    call_states: Arc<Mutex<Vec<CallState>>>,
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
    let mock = callbacks_with_accept_handle(contacts, call_states, accept_handle);
    let mut telepathy: common::MockTelepathyHandle<H> = TelepathyHandle::new(
        host,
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
/// 2. Alice's input device is slow to close (an input close gate), so her call teardown
///    holds the slot after the controller exits.
/// 3. Bob hangs up. Alice's `call_controller` logs `call_controller_result` and
///    returns; her slot is asserted still `ActiveDirect`.
/// 4. Alice presses hang-up too: `end_call` is polled once (`timeout(Duration::ZERO)`)
///    so its synchronous prefix runs — `end_call.notify_one()` latches the permit — and
///    it is confirmed pending on `wait_for_release`.
/// 5. The gate is released; the first call's teardown completes (`CallEnded`, slot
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
    let close_gate_a = OutputOpenGate::default();

    let client_a = build_client_with_accept_handle(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
            .with_input_close_gate(close_gate_a.clone()),
        call_states_a.clone(),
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

    // Bob hangs up. Alice's controller observes the goodbye and returns; her
    // teardown then waits for her input device to close, with the slot still held.
    client_b.telepathy.end_call().await;
    wait_for_log_line(
        &["call_controller_result"],
        "alice's call controller exits on bob's goodbye",
    )
    .await;
    let owner = client_a
        .telepathy
        .call_slot()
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
    close_gate_a.release();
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
    let client_b = build_client_with_accept_handle(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        mock_host(),
        call_states_b.clone(),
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
/// A pending outgoing offer crosses a real connection replacement. The
/// winner must re-drive that generation without a terminal event from the loser.
#[tokio::test(flavor = "multi_thread")]
async fn race_call_negotiation_stale_session_start_call_reports_spurious_already_active() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() < key_b.public() {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new("Amélie Durand".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("Bartholomew Okafor".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));

    let accept_probe_b = PendingAcceptProbe::default();

    let client_a = build_client_with_lookup_contacts(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        mock_host(),
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client_with_options_and_initial_contacts(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        vec![],
        &codec_config,
        mock_host(),
        call_states_b.clone(),
        Some(accept_probe_b.clone()),
        ManagerLifecycle::Single,
    )
    .await;
    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    // The lower peer's outbound dial will win on both sides. Park it until
    // the higher peer's dial is carrying an accepted offer.
    client_a.session_status_probe.park_connecting();
    client_a.telepathy.start_session(&contact_b).await;
    client_a
        .session_status_probe
        .wait_for(peer_b.as_bytes(), SessionStatus::Connecting)
        .await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    let predecessor = client_a.telepathy.session_id(&peer_b).await.unwrap();

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("caller should reserve the outgoing offer");
    accept_probe_b.wait_opened().await;
    let call_slot = &client_a.telepathy.call_slot();
    let pending = call_slot.snapshot().unwrap();
    assert_eq!(pending.state, CallSlotState::PendingOutgoing);
    assert_eq!(pending.direct_peer, Some(peer_b));
    accept_probe_b.accept();
    wait_for_log_line(
        &["hello_ack_held_for_winning_dial", &predecessor.to_string()],
        "the losing session must hold the answer for the in-flight winning dial",
    )
    .await;

    assert_eq!(call_slot.snapshot().unwrap(), pending);
    client_a.session_status_probe.release_connecting();
    wait_for_stable_session_pair(&client_a, &peer_b, &client_b, &peer_a, Some(predecessor)).await;
    let winner = client_a.telepathy.session_id(&peer_b).await.unwrap();
    wait_for_log_line(
        &["session_rearmed_pending_outgoing", &winner.to_string()],
        "the new session must re-arm the caller's pending intent",
    )
    .await;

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

    let active = call_slot.snapshot().unwrap();
    assert_eq!(active.state, CallSlotState::ActiveDirect);
    assert_eq!(active.direct_peer, Some(peer_b));
    assert_eq!(active.generation, pending.generation);
    assert_eq!(
        accept_probe_b.opened.load(Relaxed),
        1,
        "redrive must reuse the original answer"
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
/// Interleaving forced by the test. Bob is a scripted peer whose control stream is read
/// only when the test says so, like a callee whose controller is held up behind a
/// stalled network:
/// 1. Bob dials Alice; Alice calls Bob and Bob accepts; Alice reaches `Connected`.
/// 2. Alice hangs up: her controller writes a goodbye that Bob does not read and
///    releases her slot. She redials at once; her negotiation sends `Hello` and waits
///    for `HelloAck` (`outgoing_negotiation_waiting_hello_ack`).
/// 3. Bob hangs up the first call. His goodbye, written before he read Alice's, reaches
///    her waiting negotiation.
/// 4. Bob then reads Alice's goodbye and her new `Hello`, and accepts the offer.
///
/// Invariant: the call Alice placed after the double hang-up connects; the crossing
/// goodbye for the previous call must not end it. The callee's side, which reads the
/// caller's goodbye ahead of the next `Hello`, is covered end to end by the system test
/// `test_call_double_hang_up_then_next_call_connects`.
#[tokio::test(flavor = "multi_thread")]
async fn race_call_negotiation_crossing_hang_up_goodbye_ends_next_call_on_one_side_only() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let peer_a = key_a.public();
    let peer_b = key_b.public().to_string();
    let contact_b =
        Contact::new("Bartholomew Okafor".to_string(), peer_b.clone()).expect("contact b invalid");

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let client_a = build_client_with_lookup_contacts(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        mock_host(),
        call_states_a.clone(),
    )
    .await;
    let mut bob = ScriptedPeer::dial(relay_map, key_b, peer_a).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while client_a
        .telepathy
        .session_id(&contact_b.get_peer_id())
        .await
        .is_none()
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "alice never admitted bob's session"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // First call: Bob accepts it.
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice starts the first call");
    bob.accept_call().await;
    wait_for_connected(&call_states_a, "alice connects the first call").await;

    // Alice hangs up and redials at once. Bob has read nothing she wrote since.
    tokio::time::timeout(Duration::from_secs(10), client_a.telepathy.end_call())
        .await
        .expect("alice's end_call returns once her controller releases the slot");
    assert_call_slot_idle(&client_a, "alice's slot is free after her hang-up");
    let baseline_a = call_state_snapshot(&call_states_a).len();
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

    // Bob hangs up the first call before reading Alice's goodbye, then answers her new offer.
    bob.hang_up().await;
    assert_eq!(
        bob.next_frame().await,
        ScriptedFrame::Goodbye,
        "alice's hang-up of the first call precedes her new offer"
    );
    bob.accept_call().await;

    let first_a = wait_for_call_state_after(
        &call_states_a,
        baseline_a,
        |state| is_connected(state) || is_call_ended(state),
        Duration::from_secs(15),
        "alice settles the call she placed after the double hang-up",
    )
    .await;
    let settled_a = call_state_snapshot(&call_states_a)[first_a].clone();
    assert!(
        is_connected(&settled_a),
        "the call placed after a double hang-up must connect; bob's goodbye for the previous \
         call must not end it (alice: {settled_a:?})"
    );
    assert_eq!(
        log_lines_containing(&["stale_call_goodbye_ignored", &peer_b]).len(),
        1,
        "the interleaving must deliver bob's previous-call goodbye into alice's negotiation"
    );

    // The connected call is real: Alice's hang-up reaches Bob.
    client_a.telepathy.end_call().await;
    assert_eq!(
        bob.next_frame().await,
        ScriptedFrame::Goodbye,
        "bob reads alice ending the second call"
    );
    assert_call_slot_idle(&client_a, "alice's slot is free after the second call");
    bob.close();
    client_a.telepathy.shutdown().await;
}
