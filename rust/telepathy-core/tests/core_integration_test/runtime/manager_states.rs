//! The findings are in docs/findings/2026-12-01-core-race-hunt/state_lifecycle.md.

use crate::common::{
    CallbackSpec, DEFAULT_SAMPLE_RATE, MANAGER_BOUND, ManagerLifecycle, RecordingTelepathyHandle,
    SessionStatusProbe, build_client, build_client_with, call_state_snapshot,
    in_process_network_config, init_test_tracing, observe, shared_address_lookup, shared_relay_map,
    unstarted_handle, wait_for_connected, wait_for_sessions, wait_for_slot_idle,
};
use crate::signals::{EventLog, Gate};
use iroh::SecretKey;
use std::sync::{Arc, Mutex};
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CallState, CodecConfig, Contact, ManagerState, NetworkConfig};
use tokio::time::{Duration, timeout};

type RecordingHandle = RecordingTelepathyHandle<MockAudioHost<MockAudioInput, MockAudioOutput>>;

/// Records when a callback is called, which is when the Flutter binding posts the message.
type ManagerStateLog = EventLog<String>;

fn runtime_config() -> NetworkConfig {
    in_process_network_config(0, shared_relay_map())
}

async fn wait_for_states(log: &ManagerStateLog, count: usize) -> Vec<String> {
    assert!(
        log.wait_for_len(count).await,
        "expected {count} manager_state invocations, got {:?}",
        log.snapshot()
    );
    log.snapshot()
}

fn gated_handle(starting: Option<&Gate>, stopped: &Gate, log: &ManagerStateLog) -> RecordingHandle {
    let (starting, stopped, log) = (starting.cloned(), stopped.clone(), log.clone());
    let manager_state = observe(move |state: ManagerState| {
        log.record(format!("{state:?}"));
        let gate = match state {
            ManagerState::Starting => starting.clone(),
            ManagerState::Stopped => Some(stopped.clone()),
            ManagerState::Active | ManagerState::Failed => None,
        };
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.pass().await;
            }
        })
    });
    let spec = CallbackSpec {
        lifecycle: ManagerLifecycle::Restartable,
        manager_state: Some(manager_state),
        ..Default::default()
    };
    unstarted_handle(&runtime_config(), spec, SessionStatusProbe::default())
}

async fn start_ready(handle: &mut RecordingHandle) {
    let identity = SecretKey::generate();
    handle
        .set_identity(&identity.to_bytes(), Vec::new(), Vec::new())
        .await
        .expect("failed to install test identity");
    match timeout(MANAGER_BOUND, handle.start_manager_and_wait()).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => panic!("manager runtime did not apply: {error}"),
        Err(_) => panic!("manager runtime did not become ready"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn repeated_readiness_waits_follow_identity_changes_without_duplicate_starts() {
    init_test_tracing();
    let stopped = Gate::default();
    stopped.release();
    let log = ManagerStateLog::default();
    let mut handle = gated_handle(None, &stopped, &log);
    start_ready(&mut handle).await;
    handle
        .start_manager_and_wait()
        .await
        .expect("observe current runtime");
    assert_eq!(wait_for_states(&log, 2).await, ["Starting", "Active"]);

    let replacement = SecretKey::generate();
    handle
        .set_identity(&replacement.to_bytes(), Vec::new(), Vec::new())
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
    // The replacement's Active is emitted after readiness and abandoned if
    // shutdown ends its iteration before the callback is invoked.
    assert_eq!(
        wait_for_states(&log, 5).await,
        ["Starting", "Active", "Stopped", "Starting", "Active"]
    );
    handle.shutdown().await;
    assert_eq!(
        log.snapshot(),
        [
            "Starting", "Active", "Stopped", "Starting", "Active", "Stopped"
        ],
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn race_state_lifecycle_shutdown_does_not_wait_for_stalled_stopped_callback() {
    init_test_tracing();
    let gate = Gate::default();
    let mut handle = gated_handle(None, &gate, &ManagerStateLog::default());
    start_ready(&mut handle).await;

    let shutdown = tokio::spawn(async move {
        handle.shutdown().await;
    });

    if timeout(Duration::from_secs(10), gate.wait_entered())
        .await
        .is_err()
    {
        gate.release();
        panic!("manager never reached the Stopped callback");
    }

    // Teardown with the manager already running builds no endpoint.
    let finished = timeout(Duration::from_secs(3), shutdown).await;
    gate.release();
    let completed_while_parked = finished
        .map(|joined| joined.expect("the shutdown task panicked"))
        .is_ok();
    assert!(
        completed_while_parked,
        "shutdown waited on the stalled ManagerState::Stopped callback instead of \
         completing teardown: reset_sessions, room teardown, handle joins and \
         endpoint close are all ordered after the parked callback"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn race_state_lifecycle_restart_manager_is_not_pinned_by_stalled_stopped_callback() {
    init_test_tracing();
    let gate = Gate::default();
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

    let finished = timeout(MANAGER_BOUND, restart).await;
    gate.release();
    let completed_while_parked = finished
        .map(|joined| joined.expect("the restart task panicked"))
        .is_ok();
    assert!(
        completed_while_parked,
        "restart_manager pinned behind the stalled ManagerState::Stopped callback: \
         the superseded manager iteration cannot finish teardown, so the new \
         runtime revision is never applied"
    );
}

/// The frontend treats the manager state as a level. An old `Stopped` that arrived after the
/// new `Active` would show a running manager as stopped.
#[tokio::test(flavor = "multi_thread")]
async fn race_state_lifecycle_restart_invokes_manager_states_in_order_past_stalled_stopped() {
    init_test_tracing();
    let gate = Gate::default();
    let log = ManagerStateLog::default();
    let mut handle = gated_handle(None, &gate, &log);
    start_ready(&mut handle).await;
    // The restart would abandon an Active that the dispatcher has not invoked yet.
    assert_eq!(wait_for_states(&log, 2).await, ["Starting", "Active"]);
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
    let states = wait_for_states(&log, 5).await;
    let stopped_still_parked = !gate.is_released();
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

/// The restart interrupts endpoint setup, so `Starting` stays unanswered as well.
#[tokio::test(flavor = "multi_thread")]
async fn race_state_lifecycle_restart_during_setup_invokes_stopped_before_next_starting() {
    init_test_tracing();
    let starting_gate = Gate::default();
    let stopped_gate = Gate::default();
    let log = ManagerStateLog::default();
    let handle = gated_handle(Some(&starting_gate), &stopped_gate, &log);
    let identity = SecretKey::generate();
    handle
        .set_identity(&identity.to_bytes(), Vec::new(), Vec::new())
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
    let before_release = wait_for_states(&log, 3).await;
    starting_gate.release();
    let restart_result = timeout(Duration::from_secs(10), restart).await;
    let states = wait_for_states(&log, 4).await;
    let stopped_still_parked = !stopped_gate.is_released();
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

#[tokio::test(flavor = "multi_thread")]
async fn race_state_lifecycle_shutdown_interrupting_setup_parks_on_stopped_callback() {
    init_test_tracing();
    let starting_gate = Gate::default();
    let stopped_gate = Gate::default();
    let handle = gated_handle(
        Some(&starting_gate),
        &stopped_gate,
        &ManagerStateLog::default(),
    );

    let identity = SecretKey::generate();
    handle
        .set_identity(&identity.to_bytes(), Vec::new(), Vec::new())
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

    if timeout(Duration::from_secs(10), stopped_gate.wait_entered())
        .await
        .is_err()
    {
        starting_gate.release();
        stopped_gate.release();
        panic!("shutdown did not move the manager past the gated Starting callback");
    }

    // The setup that shutdown interrupts is parked before it builds the endpoint.
    let finished = timeout(Duration::from_secs(3), shutdown).await;
    starting_gate.release();
    stopped_gate.release();
    let completed_while_parked = finished
        .map(|joined| joined.expect("the shutdown task panicked"))
        .is_ok();
    assert!(
        completed_while_parked,
        "shutdown interrupting a gated setup parked on the Stopped callback: the \
         `setup_endpoint -> Ok(None)` path emits `Stopped` inline before returning \
         `Shutdown`, so a stalled frontend pins the manager exactly like the \
         main teardown path"
    );
}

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

/// A local hang-up reports no `CallEnded`, but here the user did not hang up.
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

    let client_a = build_client_with(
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
        CallbackSpec::default(),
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

    client_a.remove_contact(&contact_b).await;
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
