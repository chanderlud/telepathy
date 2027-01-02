use super::{InputOpenGate, InputOpenGatedHost, ORPHAN_STEP_BOUND};
use crate::harness::{
    CallbackCapturingAudioHost, CallbackSpec, DeviceSelectionOperation, DeviceSelectionProbe, Gate,
    InputSampleRateGate, MOCK_DEVICE_ID, ManagerLifecycle, StreamErrorProbe, build_client,
    build_client_with, call_state_snapshot, init_test_tracing, observe, shared_relay_map,
};
use crate::room::call_slot::{call_slot, wait_for_slot_idle};
use iroh::SecretKey;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, ManagerState};
use tokio::time::timeout;

/// Finding `room_controller-3`: the controller has not published a room yet, so the
/// manager teardown finds none to stop. Shutdown must still end it.
#[tokio::test(flavor = "multi_thread")]
async fn race_room_controller_shutdown_never_returns_while_join_controller_is_in_setup() {
    init_test_tracing();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let device_probe = DeviceSelectionProbe::default();
    let setup_gate = InputSampleRateGate::default();
    let input_open_gate = InputOpenGate::default();
    let host = InputOpenGatedHost {
        inner: CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
            .with_device_selection_probe(device_probe.clone())
            .with_input_sample_rate_gate(setup_gate.clone()),
        input_open_gate: input_open_gate.clone(),
    };
    let client = Arc::new(
        build_client(
            shared_relay_map(),
            SecretKey::generate(),
            vec![],
            &CodecConfig::new(true, true, 5.0),
            host,
            call_states.clone(),
        )
        .await,
    );
    client
        .telepathy
        .set_input_device(Some(MOCK_DEVICE_ID.to_string()))
        .await
        .unwrap();

    let join_task = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.telepathy.join_room(vec![]).await })
    };
    device_probe
        .wait_for(DeviceSelectionOperation::InputSampleRate, MOCK_DEVICE_ID, 1)
        .await;
    assert_eq!(
        call_slot(&client).state,
        CallSlotState::RoomCall,
        "precondition: join_room must own the RoomCall slot while parked in plan_room_capture"
    );

    setup_gate.release();

    let controller_parked = input_open_gate.wait_entered_or_slot_idle(&client).await;
    let slot_while_parked = call_slot(&client);
    let room_while_parked = client.telepathy.current_room_generation().await;
    assert!(
        controller_parked,
        "precondition: the room controller must be parked inside open_input; slot={slot_while_parked:?}"
    );
    assert!(
        room_while_parked.is_none(),
        "precondition: no RoomState may be published while the controller is still in setup_input"
    );

    let shutdown_task = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.telepathy.shutdown().await })
    };
    // The manager exits after its teardown has looked for a published room. If the input
    // opened earlier, the controller could publish first and the result would depend on
    // scheduling.
    timeout(ORPHAN_STEP_BOUND, client.telepathy.wait_for_manager_exit())
        .await
        .expect("the manager must exit before the input gate opens");
    input_open_gate.release();

    let join_outcome = match timeout(ORPHAN_STEP_BOUND, join_task).await {
        Err(_) => "still pending".to_string(),
        Ok(Err(join_error)) => format!("join task failed: {join_error}"),
        Ok(Ok(Ok(_))) => "Ok: the join completed".to_string(),
        Ok(Ok(Err(error))) => format!("Err: {error}"),
    };
    let room_after_shutdown = client.telepathy.current_room_generation().await;
    let shutdown_finished = timeout(ORPHAN_STEP_BOUND, shutdown_task).await.is_ok();

    // If a room was published after all, hang up so that the blocked shutdown can finish.
    let _ = timeout(ORPHAN_STEP_BOUND, client.telepathy.end_call()).await;
    let _ = timeout(ORPHAN_STEP_BOUND, client.telepathy.shutdown()).await;

    assert!(
        shutdown_finished,
        "BUG room_controller-3: shutdown() never returned while a room controller was parked in setup_input; \
         join outcome: {join_outcome}; room generation after shutdown began: {room_after_shutdown:?}; \
         slot while parked: {slot_while_parked:?}"
    );
}

/// The first manager lifetime ends before the room is published, and the second one is
/// still starting at shutdown, so neither teardown finds the room.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_published_between_two_manager_lifetimes_ends_at_shutdown() {
    init_test_tracing();
    let input_open_gate = InputOpenGate::default();
    let host = InputOpenGatedHost {
        inner: CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new()),
        input_open_gate: input_open_gate.clone(),
    };
    let second_start = Gate::default();
    let manager_state = {
        let (starts, second_start) = (Arc::new(AtomicUsize::new(0)), second_start.clone());
        observe(move |state| {
            let hold = matches!(state, ManagerState::Starting)
                && starts.fetch_add(1, Ordering::SeqCst) == 1;
            let second_start = second_start.clone();
            Box::pin(async move {
                if hold {
                    second_start.pass().await;
                }
            })
        })
    };
    let client = Arc::new(
        build_client_with(
            shared_relay_map(),
            SecretKey::generate(),
            vec![],
            &CodecConfig::new(true, true, 5.0),
            host,
            Arc::default(),
            CallbackSpec {
                lifecycle: ManagerLifecycle::Restartable,
                manager_state: Some(manager_state),
                ..Default::default()
            },
        )
        .await,
    );
    let join_task = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.telepathy.join_room(vec![]).await })
    };
    timeout(ORPHAN_STEP_BOUND, input_open_gate.entered_notify.notified())
        .await
        .expect("the room controller opens the microphone");

    client
        .telepathy
        .set_identity(&SecretKey::generate().to_bytes(), Vec::new(), Vec::new())
        .await
        .unwrap();
    timeout(ORPHAN_STEP_BOUND, second_start.wait_entered())
        .await
        .expect("the first lifetime ends without the unpublished room");
    input_open_gate.release();
    let joined = timeout(ORPHAN_STEP_BOUND, join_task).await.unwrap();
    assert!(
        joined.unwrap().unwrap().is_some(),
        "precondition: a join outlives the manager lifetime it started in"
    );
    assert_eq!(call_slot(&client).state, CallSlotState::RoomCall);

    let shutdown = timeout(ORPHAN_STEP_BOUND, client.telepathy.shutdown()).await;

    let slot = call_slot(&client);
    client.telepathy.end_call().await;
    assert!(shutdown.is_ok(), "shutdown waits for a room nobody ended");
    assert_eq!(slot.state, CallSlotState::Idle);
}

/// Finding `room_controller-3` before the controller exists: `shutdown()` has nothing to
/// wait for and returns, so the join must notice the shutdown itself when its device
/// query returns.
#[tokio::test(flavor = "multi_thread")]
async fn race_room_controller_shutdown_during_pre_spawn_join_publishes_no_room() {
    init_test_tracing();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let device_probe = DeviceSelectionProbe::default();
    let setup_gate = InputSampleRateGate::default();
    let input_open_gate = InputOpenGate::default();
    let host = InputOpenGatedHost {
        inner: CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
            .with_device_selection_probe(device_probe.clone())
            .with_input_sample_rate_gate(setup_gate.clone()),
        input_open_gate: input_open_gate.clone(),
    };
    let client = Arc::new(
        build_client(
            shared_relay_map(),
            SecretKey::generate(),
            vec![],
            &CodecConfig::new(true, true, 5.0),
            host,
            call_states.clone(),
        )
        .await,
    );
    client
        .telepathy
        .set_input_device(Some(MOCK_DEVICE_ID.to_string()))
        .await
        .unwrap();

    let join_task = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.telepathy.join_room(vec![]).await })
    };
    device_probe
        .wait_for(DeviceSelectionOperation::InputSampleRate, MOCK_DEVICE_ID, 1)
        .await;
    assert_eq!(
        call_slot(&client).state,
        CallSlotState::RoomCall,
        "precondition: join_room must own the RoomCall slot while parked in plan_room_capture"
    );

    let shutdown_task = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.telepathy.shutdown().await })
    };
    let shutdown_finished = timeout(ORPHAN_STEP_BOUND, shutdown_task).await.is_ok();

    setup_gate.release();
    input_open_gate.release();
    let join_outcome = match timeout(ORPHAN_STEP_BOUND, join_task).await {
        Err(_) => "still pending".to_string(),
        Ok(Err(join_error)) => format!("join task failed: {join_error}"),
        Ok(Ok(result)) => format!("{result:?}"),
    };
    let room_after_join = client.telepathy.current_room_generation().await;
    let slot_after_join = wait_for_slot_idle(&client, ORPHAN_STEP_BOUND).await;
    let input_opened = input_open_gate.was_entered();
    let states = call_state_snapshot(&call_states);

    // Settle: on a broken build a live room controller survives the shutdown.
    let _ = timeout(ORPHAN_STEP_BOUND, client.telepathy.end_call()).await;
    let _ = timeout(ORPHAN_STEP_BOUND, client.telepathy.shutdown()).await;

    assert!(
        shutdown_finished,
        "shutdown must return while the join is parked before its controller exists"
    );
    assert_eq!(
        join_outcome, "Ok(None)",
        "the join must resolve once its device query returns"
    );
    assert!(
        room_after_join.is_none() && !input_opened,
        "a join interrupted by shutdown must not spawn a controller or publish a room after shutdown returned: \
         room_generation={room_after_join:?} input_opened={input_opened} states={states:?}"
    );
    assert!(
        slot_after_join.is_some(),
        "the RoomCall slot must be released once the join observes the shutdown; slot={:?}",
        call_slot(&client)
    );
    assert!(
        !states
            .iter()
            .any(|state| matches!(state, CallState::Waiting | CallState::Connected)),
        "no Waiting/Connected may be delivered for a join interrupted by shutdown: {states:?}"
    );
}
