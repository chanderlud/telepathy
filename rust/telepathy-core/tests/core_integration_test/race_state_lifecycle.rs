//! Race-hunt reproductions: state_lifecycle scope.
//!
//! See docs/findings/2026-12-01-core-race-hunt/state_lifecycle.md for the findings
//! these tests reproduce. Every test here FAILS on the current code.

use super::common::{
    DEFAULT_SAMPLE_RATE, ManagerLifecycle, build_client, build_client_with_options,
    call_state_snapshot, init_test_tracing, shared_address_lookup, shared_relay_map,
    wait_for_connected, wait_for_sessions, wait_for_slot_idle,
};
use iroh::SecretKey;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::internal::callbacks::{MockCoreCallbacks, MockCoreStatisticsCallback};
use telepathy_core::overlay::Overlay;
use telepathy_core::types::{
    CallState, CodecConfig, Contact, ManagerState, NetworkConfig, ScreenshareConfig,
};
use tokio::sync::Notify;
use tokio::time::{Duration, timeout};

type MockHandle = TelepathyHandle<
    telepathy_core::internal::callbacks::MockCoreCallbacks,
    MockAudioHost<MockAudioInput, MockAudioOutput>,
>;

/// Parks the manager task inside a `manager_state` delivery until the test
/// releases it. Models a frontend that stops servicing callbacks exactly when
/// the backend is being torn down.
#[derive(Clone, Default)]
struct CallbackGate {
    entered: Arc<AtomicBool>,
    entered_notify: Arc<Notify>,
    released: Arc<AtomicBool>,
    released_notify: Arc<Notify>,
}

impl CallbackGate {
    fn new() -> Self {
        Self::default()
    }

    async fn wait_entered(&self) {
        loop {
            let notified = self.entered_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.entered.load(Relaxed) {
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
        loop {
            let notified = self.released_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.released.load(Relaxed) {
                return;
            }
            self.entered.store(true, Relaxed);
            self.entered_notify.notify_waiters();
            notified.await;
        }
    }
}

fn runtime_config() -> NetworkConfig {
    NetworkConfig::mock(
        0,
        shared_relay_map(),
        None,
        None,
        None,
        Some(shared_address_lookup().clone()),
    )
}

/// Records every `manager_state` invocation (the moment the callback is called,
/// which is when the Flutter binding posts the message), in invocation order.
#[derive(Clone, Default)]
struct ManagerStateLog {
    states: Arc<Mutex<Vec<String>>>,
    changed: Arc<Notify>,
}

impl ManagerStateLog {
    fn record(&self, state: &ManagerState) {
        self.states.lock().unwrap().push(format!("{state:?}"));
        self.changed.notify_waiters();
    }

    fn snapshot(&self) -> Vec<String> {
        self.states.lock().unwrap().clone()
    }

    /// Waits (bounded) until at least `count` invocations were recorded.
    async fn wait_for_len(&self, count: usize) -> Vec<String> {
        let wait = async {
            loop {
                let changed = self.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                let states = self.snapshot();
                if states.len() >= count {
                    return states;
                }
                changed.await;
            }
        };
        match timeout(Duration::from_secs(10), wait).await {
            Ok(states) => states,
            Err(_) => panic!(
                "expected {count} manager_state invocations, got {:?}",
                self.snapshot()
            ),
        }
    }
}

/// Minimal callback set mirroring `construct_mock_callbacks` (single manager
/// lifecycle, no contacts) with the `Stopped` observation parked on `stopped`
/// and, when given, the `Starting` observation parked on `starting`.
/// Every other observation resolves immediately so the only stall in the
/// system is the one under test. Every `manager_state` invocation is recorded
/// in `log`.
fn gated_callbacks(
    starting: Option<CallbackGate>,
    stopped: CallbackGate,
    log: ManagerStateLog,
) -> MockCoreCallbacks {
    let mut mock = MockCoreCallbacks::new();

    mock.expect_session_status()
        .returning(|_, _| Box::pin(async {}));

    match starting {
        Some(gate) => {
            let log = log.clone();
            mock.expect_manager_state()
                .withf(|state| matches!(state, ManagerState::Starting))
                .times(..)
                .returning(move |state| {
                    log.record(&state);
                    let gate = gate.clone();
                    Box::pin(async move { gate.wait_released().await })
                });
        }
        None => {
            let log = log.clone();
            mock.expect_manager_state()
                .withf(|state| matches!(state, ManagerState::Starting))
                .times(..)
                .returning(move |state| {
                    log.record(&state);
                    Box::pin(async {})
                });
        }
    }

    let active_log = log.clone();
    mock.expect_manager_state()
        .withf(|state| matches!(state, ManagerState::Active))
        .times(..)
        .returning(move |state| {
            active_log.record(&state);
            Box::pin(async {})
        });

    let stopped_log = log.clone();
    mock.expect_manager_state()
        .withf(|state| matches!(state, ManagerState::Stopped))
        .times(..)
        .returning(move |state| {
            stopped_log.record(&state);
            let gate = stopped.clone();
            Box::pin(async move { gate.wait_released().await })
        });

    mock.expect_manager_state()
        .withf(|state| matches!(state, ManagerState::Failed))
        .times(..)
        .returning(move |state| {
            log.record(&state);
            Box::pin(async {})
        });

    mock.expect_get_contacts()
        .returning(|| Box::pin(async { Vec::new() }));
    mock.expect_get_contact()
        .returning(|_| Box::pin(async { None }));

    mock.expect_video_lifecycle()
        .times(..)
        .returning(|_| Box::pin(async {}));

    mock.expect_get_accept_handle()
        .returning(|_, _, _| tokio::spawn(async { true }));

    mock.expect_call_state().returning(|_| Box::pin(async {}));

    mock.expect_statistics_callback().returning(|| {
        let mut mock = MockCoreStatisticsCallback::new();
        mock.expect_post().returning(move |_| Box::pin(async {}));
        mock
    });

    mock
}

fn gated_handle(
    starting: Option<&CallbackGate>,
    stopped: &CallbackGate,
    log: &ManagerStateLog,
) -> MockHandle {
    TelepathyHandle::new(
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        &runtime_config(),
        &ScreenshareConfig::default(),
        &Overlay::default(),
        &CodecConfig::new(true, true, 5.0),
        gated_callbacks(starting.cloned(), stopped.clone(), log.clone()),
    )
}

async fn start_ready(handle: &mut MockHandle) {
    let identity = SecretKey::generate();
    handle
        .set_identity(&identity.to_bytes())
        .await
        .expect("failed to install test identity");
    match timeout(Duration::from_secs(10), handle.start_manager_and_wait()).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => panic!("manager runtime did not apply: {error}"),
        Err(_) => panic!("manager runtime did not become ready"),
    }
}

/// A second wait on a running handle must observe the requested revision.
/// It must not launch another manager or replay the original Active callback.
#[tokio::test(flavor = "multi_thread")]
async fn repeated_readiness_waits_follow_identity_changes_without_duplicate_starts() {
    init_test_tracing();
    let stopped = CallbackGate::new();
    stopped.release();
    let log = ManagerStateLog::default();
    let mut handle = gated_handle(None, &stopped, &log);
    start_ready(&mut handle).await;
    handle
        .start_manager_and_wait()
        .await
        .expect("observe current runtime");
    assert_eq!(log.wait_for_len(2).await, ["Starting", "Active"]);

    let replacement = SecretKey::generate();
    handle
        .set_identity(&replacement.to_bytes())
        .await
        .expect("replace identity");
    handle
        .start_manager_and_wait()
        .await
        .expect("apply replacement runtime");
    // Readiness is observable independently of callback delivery.
    assert!(
        shared_address_lookup()
            .get_endpoint_info(replacement.public())
            .is_some()
    );
    handle.shutdown().await;
    assert_eq!(
        log.snapshot(),
        [
            "Starting", "Active", "Stopped", "Starting", "Active", "Stopped"
        ],
    );
}

/// Finding `state_lifecycle-1` (docs/findings/2026-12-01-core-race-hunt/state_lifecycle.md#state_lifecycle-1).
///
/// Mechanism: `TelepathyCore::session_manager` tears the manager down in this order:
/// `manager_state(Stopped).await` **first**, then `cancel_outbound_connections`,
/// `outbound_attempts.clear()`, `reset_sessions()`, room teardown, session-handle
/// joins and `endpoint.close()`. Unlike `Starting` (`setup_endpoint`) and `Active`
/// (`session_manager` publish), the `Stopped` delivery is not raced against
/// `stop_manager`, so a frontend that stops servicing callbacks holds the manager
/// task inside the callback and every teardown step after it never runs.
/// `TelepathyHandle::shutdown` then blocks forever awaiting the manager handle.
///
/// Interleaving forced by the test:
/// 1. Manager reaches `Active`; the `Stopped` callback is parked on a gate.
/// 2. `shutdown()` is called; `stop_manager` is cancelled and the manager loop
///    breaks into teardown, entering the parked `Stopped` callback.
/// 3. The test observes the manager parked (`wait_entered`) and then requires
///    `shutdown()` to complete while the gate stays closed.
///
/// Fails on current code with:
///   `shutdown waited on the stalled ManagerState::Stopped callback instead of
///   completing teardown` (the 3s bounded wait elapses).
///
/// Fix direction: deliver `Stopped` (and `Failed`) the way `Active` is delivered —
/// spawn the callback onto a task selected against `stop_manager`/the iteration
/// token — or move it after `reset_sessions()`/handle joins and bound it with a
/// timeout, so manager teardown never depends on the frontend answering.
#[tokio::test(flavor = "multi_thread")]
async fn race_state_lifecycle_shutdown_does_not_wait_for_stalled_stopped_callback() {
    init_test_tracing();
    let gate = CallbackGate::new();
    let mut handle = gated_handle(None, &gate, &ManagerStateLog::default());
    start_ready(&mut handle).await;

    let shutdown = tokio::spawn(async move {
        handle.shutdown().await;
    });

    // Precondition: the manager really is parked inside `Stopped`.
    if timeout(Duration::from_secs(10), gate.wait_entered())
        .await
        .is_err()
    {
        gate.release();
        panic!("manager never reached the Stopped callback");
    }

    let completed_while_parked = timeout(Duration::from_secs(3), shutdown).await.is_ok();
    gate.release();
    assert!(
        completed_while_parked,
        "shutdown waited on the stalled ManagerState::Stopped callback instead of \
         completing teardown: reset_sessions, room teardown, handle joins and \
         endpoint close are all ordered after the parked callback"
    );
}

/// Finding `state_lifecycle-1` (second public surface of the same mechanism).
///
/// Mechanism: as above. `restart_manager` replaces the desired runtime and then
/// waits for the new revision to be applied. The single manager task must first
/// leave the superseded iteration, and that teardown awaits `manager_state(Stopped)`
/// inline. A stalled `Stopped` callback therefore also pins the replacement
/// runtime: the new endpoint is never built and `wait_for_runtime_applied` never
/// returns (there is no timeout on that wait).
///
/// Interleaving forced by the test:
/// 1. Manager reaches `Active`; `Stopped` is parked on a closed gate.
/// 2. `restart_manager()` is called; the manager loop breaks `Continue` into
///    teardown and parks inside `Stopped`.
/// 3. The test requires `restart_manager()` to complete while the gate stays
///    closed (either by applying the revision or by returning an error).
///
/// Fails on current code with:
///   `restart_manager pinned behind the stalled ManagerState::Stopped callback`
/// (the 3s bounded wait elapses).
///
/// Fix direction: same as the shutdown variant.
#[tokio::test(flavor = "multi_thread")]
async fn race_state_lifecycle_restart_manager_is_not_pinned_by_stalled_stopped_callback() {
    init_test_tracing();
    let gate = CallbackGate::new();
    let mut handle = gated_handle(None, &gate, &ManagerStateLog::default());
    start_ready(&mut handle).await;

    let restart = tokio::spawn(async move {
        let _ = handle.restart_manager().await;
    });

    if timeout(Duration::from_secs(10), gate.wait_entered())
        .await
        .is_err()
    {
        gate.release();
        panic!("manager never reached the Stopped callback");
    }

    let completed_while_parked = timeout(Duration::from_secs(3), restart).await.is_ok();
    gate.release();
    assert!(
        completed_while_parked,
        "restart_manager pinned behind the stalled ManagerState::Stopped callback: \
         the superseded manager iteration cannot finish teardown, so the new \
         runtime revision is never applied"
    );
}

/// Regression for the state_lifecycle-1 fix: teardown no longer waits for
/// `Stopped` to be *answered*, but the frontend treats the manager state as a
/// level, so the callbacks must still be *invoked* in emission order. A
/// `Stopped` from the superseded iteration that reached the frontend after the
/// new iteration's `Starting`/`Active` would leave the UI showing a stopped
/// manager that is actually running.
///
/// The old iteration's `Stopped` is parked for the whole test (the frontend
/// never answers it). The restart must still complete, and the recorded
/// invocation order must be the old iteration's `Starting`, `Active`, `Stopped`,
/// then the new iteration's `Starting` and `Active`, with the stalled `Stopped`
/// still unanswered when the new `Active` is invoked.
#[tokio::test(flavor = "multi_thread")]
async fn race_state_lifecycle_restart_invokes_manager_states_in_order_past_stalled_stopped() {
    init_test_tracing();
    let gate = CallbackGate::new();
    let log = ManagerStateLog::default();
    let mut handle = gated_handle(None, &gate, &log);
    start_ready(&mut handle).await;
    let handle = Arc::new(handle);

    let restart = {
        let handle = Arc::clone(&handle);
        tokio::spawn(async move { handle.restart_manager().await })
    };
    if timeout(Duration::from_secs(10), gate.wait_entered())
        .await
        .is_err()
    {
        gate.release();
        panic!("the superseded iteration never invoked Stopped");
    }
    let restart_result = timeout(Duration::from_secs(10), restart).await;
    let states = log.wait_for_len(5).await;
    let stopped_still_parked = !gate.released.load(Relaxed);
    gate.release();
    let _ = timeout(Duration::from_secs(10), handle.shutdown()).await;

    match restart_result {
        Ok(Ok(Ok(()))) => {}
        other => panic!("restart_manager must apply the new runtime: {other:?}"),
    }
    assert!(
        stopped_still_parked,
        "precondition: the old iteration's Stopped stayed unanswered"
    );
    assert_eq!(
        states,
        ["Starting", "Active", "Stopped", "Starting", "Active"],
        "manager_state callbacks must be invoked in emission order across a restart \
         whose Stopped callback is stalled"
    );
}

/// Same ordering contract on the path where a restart interrupts endpoint setup:
/// `setup_endpoint` abandons the unanswered `Starting`, the iteration emits
/// `Stopped` and returns, and the next iteration emits `Starting` again with no
/// teardown in between. Both `Stopped` and the first `Starting` stay
/// unanswered; the recorded invocation order must still be `Starting`,
/// `Stopped`, `Starting`, `Active`.
#[tokio::test(flavor = "multi_thread")]
async fn race_state_lifecycle_restart_during_setup_invokes_stopped_before_next_starting() {
    init_test_tracing();
    let starting_gate = CallbackGate::new();
    let stopped_gate = CallbackGate::new();
    let log = ManagerStateLog::default();
    let mut handle = gated_handle(Some(&starting_gate), &stopped_gate, &log);
    let identity = SecretKey::generate();
    handle
        .set_identity(&identity.to_bytes())
        .await
        .expect("failed to install test identity");
    handle.start_manager().await;
    let handle = Arc::new(handle);

    if timeout(Duration::from_secs(10), starting_gate.wait_entered())
        .await
        .is_err()
    {
        starting_gate.release();
        stopped_gate.release();
        panic!("manager never reached the Starting callback");
    }
    let restart = {
        let handle = Arc::clone(&handle);
        tokio::spawn(async move { handle.restart_manager().await })
    };
    // The interrupted iteration's Stopped and the next iteration's Starting are
    // both invoked while the Starting gate is still closed.
    let before_release = log.wait_for_len(3).await;
    starting_gate.release();
    let restart_result = timeout(Duration::from_secs(10), restart).await;
    let states = log.wait_for_len(4).await;
    let stopped_still_parked = !stopped_gate.released.load(Relaxed);
    stopped_gate.release();
    let _ = timeout(Duration::from_secs(10), handle.shutdown()).await;

    match restart_result {
        Ok(Ok(Ok(()))) => {}
        other => panic!("restart_manager must apply the new runtime: {other:?}"),
    }
    assert!(
        stopped_still_parked,
        "precondition: the interrupted iteration's Stopped stayed unanswered"
    );
    assert_eq!(
        before_release,
        ["Starting", "Stopped", "Starting"],
        "the interrupted iteration's Stopped must be invoked before the next Starting"
    );
    assert_eq!(states, ["Starting", "Stopped", "Starting", "Active"]);
}

/// Finding `state_lifecycle-1`, second site (`core.rs:382`, the
/// `setup_endpoint -> Ok(None)` early return).
///
/// Mechanism: when `stop_manager` is cancelled while `setup_endpoint` is parked on
/// the `Starting` callback, the biased `select!` picks the cancellation arm and
/// returns `Ok(None)` — and the caller's next statement is
/// `self.callbacks.manager_state(ManagerState::Stopped).await`, unbounded, before
/// it returns `Shutdown`. The existing
/// `restart_manager_returns_stopped_when_shutdown_interrupts_setup` proves the
/// shutdown does not wait on the gated `Starting`, but its mock answers `Stopped`
/// immediately, so the test passes while the very next line would park.
///
/// Interleaving forced by the test:
/// 1. `start_manager()` (non-blocking) with `Starting` parked on a gate that is never
///    released; the test observes the manager inside `Starting`.
/// 2. `shutdown()` cancels `stop_manager`; the manager abandons `Starting` and parks
///    inside `Stopped` (observed via the second gate).
/// 3. The test requires `shutdown()` to complete while `Stopped` stays parked.
///
/// Fails on current code with:
///   `shutdown interrupting a gated setup parked on the Stopped callback`
/// (the 3s bounded wait elapses).
///
/// Fix direction: same as the teardown variant.
#[tokio::test(flavor = "multi_thread")]
async fn race_state_lifecycle_shutdown_interrupting_setup_parks_on_stopped_callback() {
    init_test_tracing();
    let starting_gate = CallbackGate::new();
    let stopped_gate = CallbackGate::new();
    let mut handle = gated_handle(
        Some(&starting_gate),
        &stopped_gate,
        &ManagerStateLog::default(),
    );

    let identity = SecretKey::generate();
    handle
        .set_identity(&identity.to_bytes())
        .await
        .expect("failed to install test identity");
    handle.start_manager().await;

    if timeout(Duration::from_secs(10), starting_gate.wait_entered())
        .await
        .is_err()
    {
        starting_gate.release();
        stopped_gate.release();
        panic!("manager never reached the Starting callback");
    }

    let shutdown = tokio::spawn(async move {
        handle.shutdown().await;
    });

    // Precondition: shutdown interrupted the gated setup and the manager is now
    // parked inside `Stopped` — the `Starting` gate is still closed.
    if timeout(Duration::from_secs(10), stopped_gate.wait_entered())
        .await
        .is_err()
    {
        starting_gate.release();
        stopped_gate.release();
        panic!("shutdown did not move the manager past the gated Starting callback");
    }

    let completed_while_parked = timeout(Duration::from_secs(3), shutdown).await.is_ok();
    starting_gate.release();
    stopped_gate.release();
    assert!(
        completed_while_parked,
        "shutdown interrupting a gated setup parked on the Stopped callback: the \
         `setup_endpoint -> Ok(None)` path emits `Stopped` inline before returning \
         `Shutdown`, so a stalled frontend pins the manager exactly like the \
         main teardown path"
    );
}

/// Polls the authoritative call-state transcript for a `CallEnded` recorded at or
/// after `after`. Bounded so a missing terminal event fails loudly instead of
/// letting the test pass vacuously.
async fn call_ended_recorded_after(call_states: &Arc<Mutex<Vec<CallState>>>, after: usize) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        if call_state_snapshot(call_states)
            .iter()
            .skip(after)
            .any(|state| matches!(state, CallState::CallEnded(..)))
        {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Finding `state_lifecycle-2` (docs/findings/2026-12-01-core-race-hunt/state_lifecycle.md#state_lifecycle-2).
///
/// Mechanism: `TelepathyHandle::stop_session` replaces the desired runtime, which
/// cancels the current manager iteration; its teardown runs `reset_sessions`,
/// which calls `SessionState::teardown()` on every session — `end_call.notify_one()`
/// followed by `stop_session.cancel()`. For a session that is in an active call,
/// `call_controller` observes that `end_call` (or the cancellation) and breaks with
/// `CallControllerOutcome::Silent`, which `call` maps to `Ok(None)` and
/// `call_handshake` maps to *no* `CallEnded` observation — the same silent path a
/// local user hang-up takes, because the frontend supposedly already knows. But
/// here the frontend did not hang up: it saw `Connected` and nothing else, while
/// the backend released the slot and stopped the audio. `call_handshake`'s comment
/// claims the session-stopped path is "handled upstream as
/// `HandshakeDispatch::SessionStopped`", yet `Ok(None)` is dispatched as
/// `HandshakeDispatch::Completed`, so no upstream path emits the terminal state.
///
/// Interleaving forced by the test:
/// 1. A and B establish a session; A calls B; both reach `Connected`.
/// 2. A calls `stop_session(contact_b)` (the "contact deleted" entry point) and the
///    test waits for the runtime to be re-applied and the call slot to be Idle,
///    i.e. teardown has fully converged.
/// 3. The test then requires a `CallEnded` on A after its `Connected`.
///
/// Fails on current code with:
///   `active call torn down by stop_session emitted no CallEnded: the frontend \
///   stays in the call screen while the slot is Idle and audio is stopped`
/// (the 3s bounded transcript poll finds no `CallEnded`).
///
/// Fix direction: distinguish "user hung up" from "session torn down under an
/// active call": when `stop_session` is cancelled while the slot is still owned by
/// this call's `expected_active` snapshot, `call_handshake` should emit
/// `CallEnded` after `release_if_match` (as every non-stopped error path already
/// does), e.g. by returning `Err(SessionStopped)` from `call_controller` on the
/// `stop_session` arm and letting the `SessionStopped` dispatch emit the terminal
/// state, or by having `call()` return `Ok(Some(..))` for a non-user-initiated
/// teardown. `set_identity` (profile switch) drives the same `reset_sessions`
/// path and is covered by the same fix.
#[tokio::test(flavor = "multi_thread")]
async fn race_state_lifecycle_stop_session_during_active_call_emits_no_call_ended() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_id_b = contact_b.get_peer_id();

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));

    // `stop_session` restarts the manager, so client a needs the multi-lifecycle mock.
    let mut client_a = build_client_with_options(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
        None,
        ManagerLifecycle::RevisionCycles(2),
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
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
        .expect("client a should start the outgoing call");
    wait_for_connected(&call_states_a, "client a").await;
    wait_for_connected(&call_states_b, "client b").await;

    let connected_index = call_state_snapshot(&call_states_a)
        .iter()
        .position(|state| matches!(state, CallState::Connected))
        .expect("client a transcript must contain the Connected observation");

    // Stop the session of the peer client a is in a call with, then wait for the
    // restart to re-apply the runtime and for the backend to release the call slot:
    // by then teardown has fully converged and any terminal event must be visible.
    client_a.stop_session_and_wait_for_runtime(&contact_b).await;
    wait_for_slot_idle(&client_a, &peer_id_b.to_string()).await;

    let ended = call_ended_recorded_after(&call_states_a, connected_index + 1).await;

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;

    assert!(
        ended,
        "active call torn down by stop_session emitted no CallEnded: the frontend \
         stays in the call screen while the slot is Idle and audio is stopped"
    );
}
