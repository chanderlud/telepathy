use crate::harness::{
    CallbackCapturingAudioHost, CallbackSpec, DEFAULT_SAMPLE_RATE, Gate, StreamErrorProbe,
    TwoClientShutdownGuard, assert_call_slot_idle, build_client, build_client_with,
    call_state_snapshot, init_test_tracing, shared_relay_map, sorted_room_members,
    wait_for_connected, wait_for_room_join_count, wait_for_sessions, wait_for_slot_idle,
    wait_for_slot_room_call,
};
use iroh::SecretKey;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact};

#[tokio::test(flavor = "multi_thread")]
async fn parked_connected_callback_does_not_block_end_call() {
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
    let connected_gate_a = Gate::default();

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
        CallbackSpec {
            connected_gate: Some(connected_gate_a.clone()),
            ..Default::default()
        },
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
        .expect("alice should start the outgoing call");

    connected_gate_a.wait_entered().await;

    let active_snapshot = client_a.telepathy.call_slot().snapshot();
    assert_eq!(
        active_snapshot.state,
        CallSlotState::ActiveDirect,
        "slot should be ActiveDirect while Connected is parked; got {active_snapshot:?}"
    );
    assert_eq!(active_snapshot.direct_peer, Some(peer_id_b));

    // A controller that awaited the parked callback would never see the hang-up.
    tokio::time::timeout(Duration::from_secs(15), client_a.telepathy.end_call())
        .await
        .expect("end_call must return promptly even when the direct Connected callback is parked");

    // `end_call` also returns when its own timeout runs out, so check the slot itself.
    wait_for_slot_idle(&client_a, &peer_id_b.to_string()).await;
    assert_call_slot_idle(
        &client_a,
        "slot must be Idle once end_call returns; a stuck controller would leave it ActiveDirect",
    );

    connected_gate_a.release();

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn parked_call_ended_callback_does_not_wedge_slot_ownership() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("wedge-client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("wedge-client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_id_b = contact_b.get_peer_id();

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let call_ended_gate_a = Gate::default();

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
        CallbackSpec {
            call_ended_gate: Some(call_ended_gate_a.clone()),
            ..Default::default()
        },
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

    let _shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("client_a should start the outgoing call");
    wait_for_connected(&call_states_a, "parked_call_ended_wedge_test").await;

    let active_snapshot = client_a.telepathy.call_slot().snapshot();
    assert_eq!(
        active_snapshot.state,
        CallSlotState::ActiveDirect,
        "slot should be ActiveDirect while the call is up; got {active_snapshot:?}"
    );
    assert_eq!(active_snapshot.direct_peer, Some(peer_id_b));

    // The slot must be released before `CallEnded` is delivered, so that a parked
    // callback cannot hold it.
    tokio::time::timeout(Duration::from_secs(15), client_b.telepathy.end_call())
        .await
        .expect("client_b end_call must return promptly");

    tokio::time::timeout(Duration::from_secs(15), call_ended_gate_a.wait_entered())
        .await
        .expect("client_a must observe CallEnded from client_b's hangup");

    wait_for_slot_idle(&client_a, &peer_id_b.to_string()).await;
    assert_call_slot_idle(
        &client_a,
        "client_a's slot must be Idle while the CallEnded callback is parked; \
         a regression would leave it ActiveDirect and wedge a fresh call",
    );

    tokio::time::timeout(
        Duration::from_secs(15),
        client_a.telepathy.start_call(&contact_b),
    )
    .await
    .expect("client_a should start a fresh call after the previous slot was released")
    .expect("client_a fresh start_call should succeed");

    call_ended_gate_a.release();
    tokio::time::timeout(Duration::from_secs(15), client_a.telepathy.end_call())
        .await
        .expect("client_a fresh-call end_call must return promptly");
    wait_for_slot_idle(&client_a, &peer_id_b.to_string()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_end_call_during_parked_waiting_callback_tears_down() {
    init_test_tracing();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let waiting_gate = Gate::default();

    let client = build_client_with(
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
        call_states.clone(),
        CallbackSpec {
            waiting_gate: Some(waiting_gate.clone()),
            ..Default::default()
        },
    )
    .await;

    client
        .telepathy
        .join_room(vec![])
        .await
        .expect("join_room should publish RoomState and return");

    waiting_gate.wait_entered().await;

    let generation = client
        .telepathy
        .current_room_generation()
        .await
        .expect("RoomState should be installed while Waiting is parked");
    assert!(
        generation > 0,
        "Waiting must be parked against a real RoomState generation; got {generation}"
    );
    wait_for_slot_room_call(&client, "slot held while Waiting parked").await;

    tokio::time::timeout(Duration::from_secs(15), client.telepathy.end_call())
        .await
        .expect("end_call must return when Waiting is parked; a stale controller would block wait_for_release forever");

    assert!(
        client.telepathy.current_room_generation().await.is_none(),
        "room_state must be cleared after end_call tore down the parked controller"
    );

    assert_call_slot_idle(
        &client,
        "end_call during parked Waiting must release the call slot",
    );

    let states = call_state_snapshot(&call_states);
    assert!(
        !states
            .iter()
            .any(|state| matches!(state, CallState::Waiting)),
        "Waiting must not be delivered after teardown won the race; states={states:?}"
    );

    waiting_gate.release();

    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn parked_call_ended_callback_does_not_wedge_room_slot_ownership() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new(
        "wedge-room-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "wedge-room-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");

    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id().to_string();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let room_members = sorted_room_members(&contact_a, &contact_b);
    let call_ended_gate_a = Gate::default();

    let host_a = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new());

    let client_a = build_client_with(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        host_a.clone(),
        call_states_a.clone(),
        CallbackSpec {
            call_ended_gate: Some(call_ended_gate_a.clone()),
            ..Default::default()
        },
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

    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client a should join room");
    client_b
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client b should join room");
    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 1).await;
    let first_generation_a = client_a
        .telepathy
        .current_room_generation()
        .await
        .expect("client_a should have RoomState after first join");

    let slot_in_room = client_a.telepathy.call_slot().snapshot();
    assert_eq!(
        slot_in_room.state,
        telepathy_core::engine::call::slot::CallSlotState::RoomCall,
        "slot should be RoomCall while the room is up; got {slot_in_room:?}"
    );

    // The panicked input task ends the room. The slot must be released before `CallEnded`
    // is delivered, so that a parked callback cannot hold it.
    host_a.panic_input.store(true, Relaxed);

    tokio::time::timeout(Duration::from_secs(15), call_ended_gate_a.wait_entered())
        .await
        .expect("client_a must observe CallEnded from its input task panic");

    let room_generation_after_panic = tokio::time::timeout(
        Duration::from_secs(15),
        client_a.telepathy.current_room_generation(),
    )
    .await
    .expect("current_room_generation must resolve within 15s");
    assert!(
        room_generation_after_panic.is_none(),
        "client_a room_state must be cleared after the controller tore down; \
         a regression would leave it installed and wedge a fresh join"
    );
    wait_for_slot_idle(&client_a, &peer_a).await;
    assert_call_slot_idle(
        &client_a,
        "client_a slot must be Idle while the CallEnded callback is parked; \
         a regression would leave it RoomCall",
    );

    // B must first leave its still-active room so that the mesh re-establishes cleanly.
    call_ended_gate_a.release();
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_b, &peer_b).await;
    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client_a should re-join room after the previous slot was released");
    client_b
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client_b should re-join room");
    wait_for_room_join_count(&call_states_a, &peer_b, 2).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 2).await;
    let second_generation_a = client_a
        .telepathy
        .current_room_generation()
        .await
        .expect("client_a should have RoomState after re-join");
    assert!(
        second_generation_a > first_generation_a,
        "re-join should bump the room generation; first={first_generation_a}, second={second_generation_a}"
    );

    shutdown_guard.disarm();
    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a).await;
    wait_for_slot_idle(&client_b, &peer_b).await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
