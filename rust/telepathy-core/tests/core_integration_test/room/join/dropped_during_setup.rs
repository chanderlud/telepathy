//! Race-hunt reproductions: room_controller scope.
//! See docs/findings/2026-12-01-core-race-hunt/room_controller.md

use super::{InputOpenGate, InputOpenGatedHost, ORPHAN_STEP_BOUND};
use crate::harness::{
    CallbackCapturingAudioHost, CallbackSpec, DeviceSelectionOperation, DeviceSelectionProbe,
    InputSampleRateGate, MOCK_DEVICE_ID, ManagerLifecycle, StreamErrorProbe, build_client,
    build_client_with, call_state_snapshot, init_test_tracing, shared_relay_map,
};
use crate::room::call_slot::{call_slot, wait_for_slot_idle};
use iroh::SecretKey;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_core::engine::call::slot::{CallSlotSnapshot, CallSlotState};
use telepathy_core::types::{CallState, CodecConfig};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

/// Finding `room_controller-1`: the join owns the slot but has not published its
/// `RoomState` yet. A hang-up in that window must still cancel it.
#[tokio::test(flavor = "multi_thread")]
async fn race_room_controller_end_call_during_pre_publication_join_is_dropped() {
    init_test_tracing();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let device_probe = DeviceSelectionProbe::default();
    let setup_gate = InputSampleRateGate::default();
    let host = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
        .with_device_selection_probe(device_probe.clone())
        .with_input_sample_rate_gate(setup_gate.clone());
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

    // The gate blocks inside the join's own poll, so the join needs a task of its own.
    let join_task = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.telepathy.join_room(vec![]).await })
    };
    device_probe
        .wait_for(DeviceSelectionOperation::InputSampleRate, MOCK_DEVICE_ID, 1)
        .await;
    let owner_while_parked = client.telepathy.call_slot().snapshot();
    assert_eq!(
        owner_while_parked.state,
        CallSlotState::RoomCall,
        "precondition: join_room must already own the RoomCall slot while parked in plan_room_capture"
    );
    assert!(
        client.telepathy.current_room_generation().await.is_none(),
        "precondition: RoomState must not be published before the controller reports ready"
    );

    timeout(Duration::from_secs(20), client.telepathy.end_call())
        .await
        .expect(
            "end_call must return while the join is parked before publication; a fix that tears the join down may wait for the bounded slot release",
        );

    setup_gate.release();
    let join_result = join_task.await.expect("join task must not panic");

    // Settle before asserting so a failure cannot leave a live controller behind.
    let room_after_hangup = client.telepathy.current_room_generation().await;
    let slot_after_hangup = client.telepathy.call_slot().snapshot();
    let states_after_hangup = call_state_snapshot(&call_states);
    if slot_after_hangup.state != CallSlotState::Idle {
        let _ = timeout(Duration::from_secs(20), client.telepathy.end_call()).await;
    }
    client.telepathy.shutdown().await;

    assert!(
        join_result.is_ok(),
        "join_room should resolve: {join_result:?}"
    );
    assert!(
        room_after_hangup.is_none(),
        "end_call during the pre-publication join window must cancel the in-flight join: room_generation={room_after_hangup:?} slot={slot_after_hangup:?} states={states_after_hangup:?}"
    );
    assert_slot_idle_after(&slot_after_hangup);
    assert!(
        !states_after_hangup
            .iter()
            .any(|state| matches!(state, CallState::Waiting | CallState::Connected)),
        "no Waiting/Connected observation may be delivered for a join the user already hung up on: {states_after_hangup:?}"
    );
}

fn assert_slot_idle_after(snapshot: &CallSlotSnapshot) {
    assert_eq!(
        snapshot.state,
        CallSlotState::Idle,
        "the RoomCall slot must be released once the hung-up join is torn down; slot={snapshot:?}"
    );
}

/// Finding `room_controller-2`: a join dropped while it plans its capture must release
/// the slot before any input opens. Without the input gate the mock input opens in
/// microseconds, and the assertions would race the cleanup of an orphaned controller.
#[tokio::test(flavor = "multi_thread")]
async fn race_room_controller_dropped_pre_spawn_join_leaks_room_call_slot() {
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
    let owner_while_parked = call_slot(&client);
    assert_eq!(
        owner_while_parked.state,
        CallSlotState::RoomCall,
        "precondition: join_room must already own the RoomCall slot while parked in plan_room_capture"
    );
    assert!(
        client.telepathy.current_room_generation().await.is_none(),
        "precondition: no RoomState may exist before the controller is spawned"
    );

    // The abort takes effect only once the poll yields, after it has spawned the
    // controller.
    join_task.abort();
    setup_gate.release();
    let aborted = join_task
        .await
        .expect_err("aborted join task must not complete");

    // If the slot is released without an input open, the retry's controller must not park
    // on the gate.
    let orphan_parked_in_input_open = input_open_gate.wait_entered_or_slot_idle(&client).await;
    let slot_after_abort = call_slot(&client);
    let room_after_abort = client.telepathy.current_room_generation().await;
    if slot_after_abort.state == CallSlotState::Idle {
        input_open_gate.release();
    }

    let end_call = timeout(ORPHAN_STEP_BOUND, client.telepathy.end_call()).await;
    let retry = match timeout(ORPHAN_STEP_BOUND, client.telepathy.join_room(vec![])).await {
        Ok(Ok(_)) => "ok".to_string(),
        Ok(Err(error)) => format!("error: {error}"),
        Err(elapsed) => format!("timed out: {elapsed}"),
    };
    let slot_after_retry = call_slot(&client);

    // A retry that succeeded owns the slot itself, so wait only after a failed one.
    let slot_after_orphan_released = if retry != "ok" {
        input_open_gate.release();
        wait_for_slot_idle(&client, ORPHAN_STEP_BOUND).await
    } else {
        None
    };

    // Settle: tear down whatever the retry published before asserting.
    let _ = timeout(ORPHAN_STEP_BOUND, client.telepathy.end_call()).await;
    let _ = timeout(ORPHAN_STEP_BOUND, client.telepathy.shutdown()).await;

    assert!(
        aborted.is_cancelled(),
        "the join task must have been cancelled: {aborted}"
    );
    assert!(
        end_call.is_ok(),
        "end_call must return after an aborted join"
    );
    assert!(
        room_after_abort.is_none(),
        "precondition: the dropped join must not publish RoomState; the orphan stays inside setup_input"
    );
    assert_eq!(
        slot_after_abort.state,
        CallSlotState::Idle,
        "a dropped pre-spawn join_room must release the RoomCall slot: orphan_parked_in_input_open={orphan_parked_in_input_open} slot={slot_after_abort:?} slot_after_gate_release={slot_after_orphan_released:?}"
    );
    assert_eq!(
        retry, "ok",
        "a retry after the dropped join must acquire the slot (CallAlreadyActive means the slot leaked); slot_after_retry={slot_after_retry:?}"
    );
}

/// Whoever cancels a join can start the next call as soon as the join has returned, also
/// while the room's microphone still opens.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_join_returns_once_its_room_has_released_the_slot() {
    init_test_tracing();
    let input_open_gate = InputOpenGate::default();
    let host = InputOpenGatedHost {
        inner: CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new()),
        input_open_gate: input_open_gate.clone(),
    };
    let client = Arc::new(
        build_client(
            shared_relay_map(),
            SecretKey::generate(),
            vec![],
            &CodecConfig::new(true, true, 5.0),
            host,
            Arc::default(),
        )
        .await,
    );
    let operation = CancellationToken::new();
    let join_task = tokio::spawn({
        let (client, operation) = (Arc::clone(&client), operation.clone());
        async move {
            client
                .telepathy
                .join_room_with_operation(vec![], &operation)
                .await
        }
    });
    timeout(ORPHAN_STEP_BOUND, input_open_gate.entered_notify.notified())
        .await
        .expect("the room controller opens the microphone");

    operation.cancel();
    let joined = timeout(ORPHAN_STEP_BOUND, join_task).await;
    let slot = call_slot(&client);
    input_open_gate.release();

    let joined = joined.expect("the join waits for the microphone to open");
    assert!(joined.unwrap().unwrap().is_none());
    assert_slot_idle_after(&slot);
    client.telepathy.shutdown().await;
}

/// The controller shares the only worker with the task that drops the join, so it cannot
/// release the slot before that task has asked for the restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn dropped_join_after_spawn_leaves_slot_release_to_its_controller() {
    init_test_tracing();
    let gate = InputOpenGate::default();
    let states = Arc::new(Mutex::new(Vec::new()));
    let client = Arc::new(
        build_client(
            shared_relay_map(),
            SecretKey::generate(),
            vec![],
            &CodecConfig::new(true, true, 5.0),
            InputOpenGatedHost {
                inner: CallbackCapturingAudioHost::new(
                    StreamErrorProbe::new(),
                    StreamErrorProbe::new(),
                ),
                input_open_gate: gate.clone(),
            },
            states.clone(),
        )
        .await,
    );

    let dropped_join = tokio::spawn({
        let (client, gate) = (Arc::clone(&client), gate.clone());
        async move {
            // Drop the actual join future while its controller waits for open_input.
            tokio::select! {
                result = client.telepathy.join_room(vec![]) => panic!("join finished before input opened: {result:?}"),
                result = timeout(ORPHAN_STEP_BOUND, gate.entered_notify.notified()) => result.unwrap(),
            }
            let owner = call_slot(&client);
            (owner, client.telepathy.restart_manager().await)
        }
    });
    let (owner, restart) = dropped_join.await.unwrap();
    let released = timeout(
        ORPHAN_STEP_BOUND,
        client.telepathy.call_slot().wait_for_release(owner),
    )
    .await;
    gate.release();
    assert_eq!(owner.state, CallSlotState::RoomCall);
    assert_eq!(
        restart.unwrap_err().to_string(),
        telepathy_core::engine::error::Error::from(
            telepathy_core::engine::error::ErrorKind::ManagerRestartDuringCall
        )
        .to_string()
    );
    released.expect("the controller must release the slot while the microphone still opens");
    assert!(client.telepathy.current_room_generation().await.is_none());
    assert!(call_state_snapshot(&states).is_empty());

    client.telepathy.join_room(vec![]).await.unwrap();
    assert_ne!(call_slot(&client), owner);
    assert!(client.telepathy.current_room_generation().await.is_some());
    client.telepathy.end_call().await;
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn manager_iteration_change_during_input_setup_preserves_hangup() {
    use telepathy_core::engine::error::{Error, ErrorKind};

    init_test_tracing();
    let key = SecretKey::generate();
    let gate = InputOpenGate::default();
    let states = Arc::new(Mutex::new(Vec::new()));
    let client = build_client_with(
        shared_relay_map(),
        key.clone(),
        vec![],
        &CodecConfig::new(true, true, 5.0),
        InputOpenGatedHost {
            inner: CallbackCapturingAudioHost::new(
                StreamErrorProbe::new(),
                StreamErrorProbe::new(),
            ),
            input_open_gate: gate.clone(),
        },
        states.clone(),
        CallbackSpec {
            lifecycle: ManagerLifecycle::RevisionCycles(2),
            ..Default::default()
        },
    )
    .await;

    let mut join = std::pin::pin!(client.telepathy.join_room(vec![]));
    tokio::select! {
        result = &mut join => panic!("join finished before input opened: {result:?}"),
        result = timeout(ORPHAN_STEP_BOUND, gate.entered_notify.notified()) => result.unwrap(),
    }
    // Reapplying the identity cancels the old iteration. A second join must
    // cross readiness for the replacement before it can observe the busy slot.
    let replacement = timeout(ORPHAN_STEP_BOUND, async {
        client
            .telepathy
            .set_identity(&key.to_bytes(), Vec::new(), Vec::new())
            .await
            .unwrap();
        client.telepathy.join_room(vec![]).await
    })
    .await;
    let room_before_the_hangup = call_slot(&client).state;
    let hung_up = async { tokio::join!(join, client.telepathy.end_call()) };
    let hung_up = timeout(ORPHAN_STEP_BOUND, hung_up).await;
    gate.release();
    assert_eq!(
        replacement.unwrap().unwrap_err().to_string(),
        Error::from(ErrorKind::CallAlreadyActive).to_string()
    );
    assert_eq!(
        room_before_the_hangup,
        CallSlotState::RoomCall,
        "iteration teardown lost the unpublished join"
    );
    let (result, ()) = hung_up.expect("the hang-up waited for the microphone");
    result.unwrap();
    assert_slot_idle_after(&call_slot(&client));
    assert!(client.telepathy.current_room_generation().await.is_none());
    assert!(call_state_snapshot(&states).is_empty());
    client.telepathy.shutdown().await;
}
