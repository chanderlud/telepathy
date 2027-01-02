use crate::harness::{
    CallbackCapturingAudioHost, CallbackSpec, DEFAULT_SAMPLE_RATE, DeviceSelectionOperation,
    DeviceSelectionProbe, Gate, InputSampleRateGate, MOCK_DEVICE_ID, OutputOpenGate,
    StreamErrorProbe, assert_call_slot_idle, build_client, build_client_with, call_state_snapshot,
    init_test_tracing, shared_address_lookup, shared_relay_map, sorted_room_members,
    wait_for_sessions, wait_for_slot_idle, wait_for_slot_room_call,
};
use iroh::{EndpointAddr, SecretKey};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_room_join_before_acquisition_leaves_slot_idle() {
    init_test_tracing();
    let client = build_client(
        shared_relay_map(),
        SecretKey::generate(),
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    let cancelled = CancellationToken::new();
    cancelled.cancel();

    client
        .telepathy
        .join_room_with_operation(vec![], &cancelled)
        .await
        .expect("a cancelled room operation is a successful no-op");

    assert_call_slot_idle(
        &client,
        "cancelling before room acquisition must leave the slot idle",
    );
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_room_join_after_acquisition_does_not_publish_or_promote_room() {
    init_test_tracing();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let device_probe = DeviceSelectionProbe::default();
    let setup_gate = InputSampleRateGate::default();
    let host = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
        .with_device_selection_probe(device_probe.clone())
        .with_input_sample_rate_gate(setup_gate.clone());
    let client = build_client(
        shared_relay_map(),
        SecretKey::generate(),
        vec![],
        &CodecConfig::new(true, true, 5.0),
        host,
        call_states.clone(),
    )
    .await;
    client
        .telepathy
        .set_input_device(Some(MOCK_DEVICE_ID.to_string()))
        .await
        .unwrap();

    let operation = CancellationToken::new();
    let cancel_after_setup_starts = {
        let device_probe = device_probe.clone();
        let operation = operation.clone();
        let setup_gate = setup_gate.clone();
        tokio::spawn(async move {
            device_probe
                .wait_for(DeviceSelectionOperation::InputSampleRate, MOCK_DEVICE_ID, 1)
                .await;
            operation.cancel();
            setup_gate.release();
        })
    };

    client
        .telepathy
        .join_room_with_operation(vec![], &operation)
        .await
        .expect("cancelled room join should complete without error");
    cancel_after_setup_starts
        .await
        .expect("setup cancellation task should finish");

    let states = call_state_snapshot(&call_states);
    let published_room = client.telepathy.current_room_generation().await.is_some();
    let cancelled_slot = client.telepathy.call_slot().snapshot();
    let promoted = states
        .iter()
        .any(|state| matches!(state, CallState::Waiting | CallState::Connected));
    if published_room
        || cancelled_slot.state != telepathy_core::engine::call::slot::CallSlotState::Idle
        || promoted
    {
        client.telepathy.end_call().await;
        client.telepathy.shutdown().await;
    }
    assert!(
        !promoted,
        "cancelled room join must not publish Waiting or Connected; states={states:?}"
    );
    assert!(
        !published_room,
        "cancelled room join must leave room_state unpublished"
    );
    assert_eq!(
        cancelled_slot.state,
        telepathy_core::engine::call::slot::CallSlotState::Idle,
        "cancelled room join after setup must release RoomCall ownership; slot={cancelled_slot:?}"
    );

    client
        .telepathy
        .join_room(vec![])
        .await
        .expect("fresh room join should acquire ownership after cancellation cleanup");
    wait_for_slot_room_call(&client, "fresh room join after cancelled setup").await;
    assert!(
        client.telepathy.current_room_generation().await.is_some(),
        "fresh room join should publish a new room_state"
    );

    client.telepathy.end_call().await;
    assert_call_slot_idle(
        &client,
        "fresh room retry should release ownership on end_call",
    );
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_room_join_while_queuing_members_resolves_and_tears_down() {
    init_test_tracing();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let waiting = Gate::default();
    let (identity, member) = loop {
        let member = SecretKey::generate().public();
        let identity = SecretKey::generate();
        if identity.public() < member {
            break (identity, member);
        }
    };
    // A dial that fails would queue Inactive behind the parked Connecting, and the room's
    // Waiting hands it over. The member is there and never answers.
    let relay_map = shared_relay_map();
    let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    shared_address_lookup()
        .add_endpoint_info(EndpointAddr::new(member).with_ip_addr(socket.local_addr().unwrap()));
    let client = build_client_with(
        relay_map,
        identity,
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states.clone(),
        CallbackSpec {
            waiting_gate: Some(waiting.clone()),
            ..Default::default()
        },
    )
    .await;

    // Park a real member dial while the published controller is delivering
    // Waiting. Cancellation must clear ownership while both callbacks are parked.
    client.session_status_probe.park_connecting();
    let operation = CancellationToken::new();
    let join = client
        .telepathy
        .join_room_with_operation(vec![member.to_string()], &operation);
    let cancel = async {
        tokio::time::timeout(Duration::from_secs(10), waiting.wait_entered())
            .await
            .expect("room controller must reach Waiting");
        client
            .session_status_probe
            .wait_for(member.as_bytes(), SessionStatus::Connecting)
            .await;
        let generation = client.telepathy.current_room_generation().await.unwrap();
        operation.cancel();
        wait_for_slot_idle(&client, &member.to_string()).await;
        generation
    };
    let (joined, cancelled_generation) = tokio::join!(join, cancel);
    joined.expect("cancelled room join should resolve cleanly");
    waiting.release();
    client.session_status_probe.release_connecting();

    assert_eq!(client.telepathy.current_room_generation().await, None);
    assert_call_slot_idle(
        &client,
        "cancelling the published room must release the slot",
    );

    // Neither the released Waiting callback nor the obsolete member dial
    // should deliver a late promotion after the controller has torn down.
    sleep(Duration::from_millis(500)).await;
    let states = call_state_snapshot(&call_states);
    assert!(
        !states
            .iter()
            .any(|state| matches!(state, CallState::Waiting | CallState::Connected)),
        "cancelled room must never deliver Waiting or Connected; states={states:?}"
    );

    client
        .telepathy
        .join_room(vec![])
        .await
        .expect("slot should accept a new room");
    let retry_generation = client.telepathy.current_room_generation().await.unwrap();
    assert_ne!(retry_generation, cancelled_generation);
    client.telepathy.end_call().await;
    wait_for_slot_idle(&client, &member.to_string()).await;
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_room_interrupts_gated_peer_output_setup() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("room-output-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("room-output-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let peer_a = contact_a.get_peer_id().to_string();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let room_members = sorted_room_members(&contact_a, &contact_b);

    let device_probe = DeviceSelectionProbe::default();
    let output_gate = OutputOpenGate::default();
    let host_a = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
        .with_device_selection_probe(device_probe.clone())
        .with_output_open_gate(output_gate.clone());

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        host_a,
        call_states_a.clone(),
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
        .set_output_device(Some(MOCK_DEVICE_ID.to_string()))
        .await
        .unwrap();

    let operation_a = CancellationToken::new();
    // B's `RoomJoin(a)` does not show that A is parked. B emits it after its own
    // admission, so cancelling on it can end A's room before A opens an output. The
    // waiter needs a blocking thread, see `OutputOpenGate::wait_until_entered`.
    let cancel_after_open_output = {
        let operation = operation_a.clone();
        let output_gate = output_gate.clone();
        tokio::task::spawn_blocking(move || {
            output_gate.wait_until_entered();
            operation.cancel();
            output_gate.release();
        })
    };

    client_a
        .telepathy
        .join_room_with_operation(room_members.clone(), &operation_a)
        .await
        .expect("client a should join room");
    client_b
        .telepathy
        .join_room(room_members)
        .await
        .expect("client b should join room");

    cancel_after_open_output
        .await
        .expect("output gate cancellation task should finish");
    // The gated open was A's per-peer output on the selected device.
    device_probe
        .wait_for(DeviceSelectionOperation::OpenOutput, MOCK_DEVICE_ID, 1)
        .await;

    wait_for_slot_idle(&client_a, &peer_a).await;
    assert!(
        client_a.telepathy.current_room_generation().await.is_none(),
        "A's room_state must be cleared after cancelling gated peer output setup"
    );

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
