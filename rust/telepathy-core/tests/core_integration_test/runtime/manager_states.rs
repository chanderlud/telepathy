//! The findings are in docs/findings/2026-12-01-core-race-hunt/state_lifecycle.md.

use crate::common::{
    CallbackCapturingAudioHost, CallbackSpec, DEFAULT_SAMPLE_RATE, InputSampleRateGate,
    MANAGER_BOUND, ManagerLifecycle, RecordingTelepathyHandle, SessionStatusProbe,
    StreamErrorProbe, build_client, build_client_with, call_state_snapshot,
    in_process_network_config, init_test_tracing, observe, shared_address_lookup, shared_relay_map,
    unstarted_handle, wait_for_call_ended_contains, wait_for_connected, wait_for_sessions,
    wait_for_slot_idle,
};
use crate::signals::{EventLog, Gate};
use iroh::SecretKey;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CallState, CodecConfig, Contact, ManagerState, NetworkConfig};
use tokio::time::{Duration, Instant, timeout};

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

/// A worker that panicked may leave a published session nobody reads. Every session of that
/// manager lifetime ends with it, and the next lifetime connects the contacts again.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_panics_restarts_the_manager_and_every_session() {
    init_test_tracing();
    let codec = CodecConfig::new(true, true, 5.0);
    let mut keys = [(); 3].map(|()| SecretKey::generate());
    // The client dials, and the lower key keeps the connection it dialed.
    keys.sort_by_key(SecretKey::public);
    let [key, caller_key, bystander_key] = keys;
    let contact = |name: &str, key: &SecretKey| {
        Contact::new(name.to_string(), key.public().to_string()).unwrap()
    };
    let me = contact("Ife Bankole", &key);
    let (caller, bystander) = (
        contact("Mei Tanaka", &caller_key),
        contact("Björn", &bystander_key),
    );
    let device = InputSampleRateGate::default();
    device.release();
    let log = ManagerStateLog::default();
    let states = {
        let log = log.clone();
        observe(move |state: ManagerState| {
            log.record(format!("{state:?}"));
            Box::pin(async {})
        })
    };
    let client = build_client_with(
        shared_relay_map(),
        key,
        vec![caller.clone(), bystander.clone()],
        &codec,
        CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
            .with_input_sample_rate_gate(device.clone()),
        Arc::default(),
        CallbackSpec {
            lifecycle: ManagerLifecycle::Restartable,
            manager_state: Some(states),
            ..Default::default()
        },
    )
    .await;
    let peer = async |key| {
        let host = MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        );
        build_client(
            shared_relay_map(),
            key,
            vec![me.clone()],
            &codec,
            host,
            Arc::default(),
        )
        .await
    };
    let caller_client = peer(caller_key).await;
    let bystander_client = peer(bystander_key).await;
    // The next manager lifetime dials the contacts that were started.
    client.telepathy.start_session(&caller).await;
    client.telepathy.start_session(&bystander).await;
    wait_for_sessions(&client, &caller, &caller_client, &me).await;
    wait_for_sessions(&client, &bystander, &bystander_client, &me).await;
    let bystander_id = bystander.get_peer_id();
    let before = client.telepathy.session_id(&bystander_id).await.unwrap();

    device.release_panicking_one();
    caller_client.telepathy.start_call(&me).await.unwrap();

    let heard = wait_for_states(&log, 6).await;
    assert_eq!(heard[2..], ["Stopped", "Failed", "Starting", "Active"]);
    wait_for_sessions(&client, &bystander, &bystander_client, &me).await;
    let after = client.telepathy.session_id(&bystander_id).await;
    assert_ne!(after, Some(before), "no session outlives its manager");

    client.telepathy.shutdown().await;
    caller_client.telepathy.shutdown().await;
    bystander_client.telepathy.shutdown().await;
}

/// The call is active when its devices open, and the manager lifetime that ends with the
/// panic leaves active calls to their controllers.
#[tokio::test(flavor = "multi_thread")]
async fn a_driver_that_panics_on_the_speaker_ends_the_call_and_the_next_one_connects() {
    init_test_tracing();
    let (key_a, key_b) = (SecretKey::generate(), SecretKey::generate());
    let contact_a = Contact::new("Bảo Trân".into(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Emre Yıldız".into(), key_b.public().to_string()).unwrap();
    let client = async |key, contact: &Contact, host, calls: &Arc<Mutex<Vec<CallState>>>| {
        build_client_with(
            shared_relay_map(),
            key,
            vec![contact.clone()],
            &CodecConfig::new(true, true, 5.0),
            host,
            Arc::clone(calls),
            CallbackSpec {
                lifecycle: ManagerLifecycle::Restartable,
                ..Default::default()
            },
        )
        .await
    };
    let host = || CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new());
    let (host_a, calls_a, calls_b) = (host(), Arc::default(), Arc::default());
    let client_a = client(key_a, &contact_b, host_a.clone(), &calls_a).await;
    let client_b = client(key_b, &contact_a, host(), &calls_b).await;
    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    host_a.panic_output_open.store(true, Relaxed);
    client_a.telepathy.start_call(&contact_b).await.unwrap();

    let ended = "The call ended unexpectedly";
    wait_for_call_ended_contains(&calls_a, ended, false, "the call").await;
    wait_for_slot_idle(&client_a, "the caller").await;
    wait_for_slot_idle(&client_b, "the callee").await;
    calls_a.lock().unwrap().clear();
    client_a.telepathy.start_manager_and_wait().await.unwrap();
    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    client_a.telepathy.start_call(&contact_b).await.unwrap();
    wait_for_connected(&calls_a, "the next call").await;

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// Without the waits, a manager that cannot start would report failures without a pause.
#[tokio::test(flavor = "multi_thread")]
async fn a_manager_that_cannot_start_waits_longer_after_each_failure() {
    init_test_tracing();
    let failures = EventLog::<Instant>::default();
    let manager_state = {
        let failures = failures.clone();
        observe(move |state| {
            if matches!(state, ManagerState::Failed) {
                failures.record(Instant::now());
            }
            Box::pin(async {})
        })
    };
    // It has no identity, so each start fails at once.
    let handle = unstarted_handle(
        &runtime_config(),
        CallbackSpec {
            lifecycle: ManagerLifecycle::Restartable,
            manager_state: Some(manager_state),
            ..Default::default()
        },
        SessionStatusProbe::default(),
    );
    handle.start_manager().await;

    let failed_three_times = failures.wait_for_len(3).await;
    let stopped = timeout(Duration::from_secs(5), handle.shutdown()).await;

    assert!(failed_three_times, "the manager gave up");
    stopped.expect("shutdown ends the wait");
    let at = failures.snapshot();
    // Each wait counts from the start before it, which is a moment before its failure.
    let slack = Duration::from_millis(100);
    assert!(at[1] - at[0] > Duration::from_millis(500) - slack);
    assert!(at[2] - at[1] > Duration::from_millis(1_000) - slack);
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
