use crate::harness::{
    CallbackCapturingAudioHost, CallbackSpec, DEFAULT_SAMPLE_RATE, DeviceSelectionOperation,
    DeviceSelectionProbe, InputSampleRateGate, MOCK_DEVICE_ID, PendingAcceptProbe, RoomEventKind,
    StreamErrorProbe, TwoClientShutdownGuard, assert_room_event_sequence, build_client,
    build_client_with, call_state_snapshot, init_test_tracing, room_join_count, room_leave_count,
    shared_relay_map, sorted_room_members, wait_for_connected, wait_for_initial_sessions,
    wait_for_log_line, wait_for_no_extra_room_leave, wait_for_room_join_count, wait_for_sessions,
    wait_for_slot_idle, wait_for_slot_room_call,
};
use iroh::SecretKey;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CodecConfig, Contact};
use tokio::time::sleep;

#[tokio::test(flavor = "multi_thread")]
async fn stale_incoming_prompt_transport_stop_releases_slot_before_room_join() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("timeout-caller-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("timeout-callee-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let accept_probe_b = PendingAcceptProbe::default();
    let client_a = build_client(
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
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    let client_b = build_client_with(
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
        Arc::new(Mutex::new(Vec::new())),
        CallbackSpec {
            accept_probe: Some(accept_probe_b.clone()),
            ..Default::default()
        },
    )
    .await;
    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    client_a.telepathy.start_session(&contact_b).await;
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("caller should start direct call");
    accept_probe_b.wait_opened().await;

    let callee_session = client_b.telepathy.session_id(&peer_a).await.unwrap();
    let pending = client_b.telepathy.call_slot().snapshot();
    assert_eq!(pending.state, CallSlotState::PendingIncoming);
    assert_eq!(pending.direct_peer, Some(peer_a));

    // Shut down the caller while its offer is still in the platform prompt.
    client_a.telepathy.shutdown().await;
    accept_probe_b.wait_cancelled().await;

    client_b
        .telepathy
        .join_room(vec![])
        .await
        .expect("callee should immediately enter a room after stale incoming call stops");
    wait_for_slot_room_call(&client_b, "callee after stale incoming stop").await;

    wait_for_log_line(
        &["session_cleaned_up", &callee_session.to_string()],
        "the original callee transport must finish after the caller shuts down",
    )
    .await;
    assert_eq!(client_b.telepathy.session_id(&peer_a).await, None);
    assert_eq!(accept_probe_b.opened.load(Relaxed), 1);

    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_b, &peer_a.to_string()).await;
    shutdown_guard.disarm();
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_client_room_join_connects_and_reports_join() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("room-client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("room-client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id().to_string();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let room_members = sorted_room_members(&contact_a, &contact_b);

    let client_a = build_client(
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
        .join_room(room_members.clone())
        .await
        .expect("client a should join room");
    client_b
        .telepathy
        .join_room(room_members)
        .await
        .expect("client b should join room");

    wait_for_slot_room_call(&client_a, "client_a_pre_join").await;
    wait_for_slot_room_call(&client_b, "client_b_pre_join").await;

    let generation_a = client_a
        .telepathy
        .current_room_generation()
        .await
        .expect("client_a should have an installed RoomState after wait_for_slot_room_call");
    let generation_b = client_b
        .telepathy
        .current_room_generation()
        .await
        .expect("client_b should have an installed RoomState after wait_for_slot_room_call");
    assert!(
        generation_a > 0,
        "client_a room generation should be a positive value after join_room; got {generation_a}"
    );
    assert!(
        generation_b > 0,
        "client_b room generation should be a positive value after join_room; got {generation_b}"
    );

    wait_for_connected(&call_states_a, "alice").await;
    wait_for_connected(&call_states_b, "bob").await;
    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 1).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_b, 0, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_a, 0, Duration::from_secs(1)).await;

    let states_a = call_state_snapshot(&call_states_a);
    let states_b = call_state_snapshot(&call_states_b);
    assert_eq!(
        room_join_count(&states_a, &peer_b),
        1,
        "client a should observe exactly one RoomJoin for client b; got states={states_a:?}"
    );
    assert_eq!(
        room_join_count(&states_b, &peer_a),
        1,
        "client b should observe exactly one RoomJoin for client a; got states={states_b:?}"
    );
    assert_eq!(
        room_leave_count(&states_a, &peer_b),
        0,
        "client a should not observe a RoomLeave while the room is stable; got states={states_a:?}"
    );
    assert_eq!(
        room_leave_count(&states_b, &peer_a),
        0,
        "client b should not observe a RoomLeave while the room is stable; got states={states_b:?}"
    );
    assert_room_event_sequence(&states_a, &peer_b, [RoomEventKind::Join]);
    assert_room_event_sequence(&states_b, &peer_a, [RoomEventKind::Join]);

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_duplicate_join_is_busy_then_idempotent() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("room-client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("room-client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let peer_a = contact_a.get_peer_id().to_string();
    let room_members = sorted_room_members(&contact_a, &contact_b);

    let client_a = build_client(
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
        Default::default(),
    )
    .await;

    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("first join_room should succeed");
    wait_for_slot_room_call(&client_a, "after first join").await;

    let second = client_a.telepathy.join_room(room_members.clone()).await;
    assert!(
        second.is_err(),
        "second join_room while the slot is RoomCall must return Err; got {second:?}"
    );

    client_a.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a).await;

    let first_generation = 1u64;
    client_a
        .telepathy
        .join_room(room_members)
        .await
        .expect("post-end_call join_room should succeed");
    wait_for_slot_room_call(&client_a, "after post-end_call join").await;
    let second_generation = client_a
        .telepathy
        .current_room_generation()
        .await
        .expect("client_a should have RoomState after post-end_call join");
    assert!(
        second_generation > first_generation,
        "post-end_call join_room should bump the room generation; first={first_generation}, second={second_generation}"
    );

    client_a.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cold_room_join_admits_member_before_room_state_publication() {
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
    let contact_a = Contact::new("cold-room-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("cold-room-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_a_str = peer_a.to_string();
    let peer_b_str = peer_b.to_string();
    let room_members = sorted_room_members(&contact_a, &contact_b);

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));

    // The gate holds B's join before it publishes its `RoomState`.
    let device_probe_b = DeviceSelectionProbe::default();
    let input_gate_b = InputSampleRateGate::default();
    let host_b = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
        .with_device_selection_probe(device_probe_b.clone())
        .with_input_sample_rate_gate(input_gate_b.clone());

    // Neither is a contact of the other, so A's dial takes the room-admission path.
    let client_a = build_client(
        relay_map,
        key_a,
        vec![],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![],
        &codec_config,
        host_b,
        call_states_b.clone(),
    )
    .await;

    // B's input device must resolve to MOCK_DEVICE_ID so the device-selection
    // probe records the matching id when `input_sample_rate` is reached.
    client_b
        .telepathy
        .set_input_device(Some(MOCK_DEVICE_ID.to_string()))
        .await
        .unwrap();

    let client_b = Arc::new(client_b);

    // The gate blocks the polling thread, so B's join needs a task of its own.
    let b_join_handle = {
        let members = room_members.clone();
        let client_b = Arc::clone(&client_b);
        tokio::spawn(async move { client_b.telepathy.join_room(members).await })
    };

    // Deterministically confirm B is parked inside `plan_room_capture` before A
    // joins: the probe records InputSampleRate before the gate blocks.
    device_probe_b
        .wait_for(DeviceSelectionOperation::InputSampleRate, MOCK_DEVICE_ID, 1)
        .await;

    client_a
        .telepathy
        .join_room(room_members)
        .await
        .expect("client a should join room");

    let admitted = async {
        while client_b.telepathy.session_id(&peer_a).await.is_none() {
            sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), admitted)
        .await
        .expect("B admits a room member that is not a contact");
    assert!(
        client_b.telepathy.current_room_generation().await.is_none(),
        "B must admit A before publishing RoomState"
    );

    // Await B's join before asserting, so that a failed assertion cannot strand the
    // blocked task.
    input_gate_b.release();
    let b_join_result = b_join_handle
        .await
        .expect("b join task should complete after gate release");
    b_join_result.expect("client b should join room after gate release");

    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    wait_for_slot_room_call(&client_a, "client_a after cold room join").await;
    wait_for_slot_room_call(&client_b, "client_b after cold room join").await;
    wait_for_room_join_count(&call_states_a, &peer_b_str, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a_str, 1).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_b_str, 0, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_a_str, 0, Duration::from_secs(1)).await;

    let states_a = call_state_snapshot(&call_states_a);
    let states_b = call_state_snapshot(&call_states_b);
    assert_room_event_sequence(&states_a, &peer_b_str, [RoomEventKind::Join]);
    assert_room_event_sequence(&states_b, &peer_a_str, [RoomEventKind::Join]);

    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;

    shutdown_guard.disarm();
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn six_peer_room_builds_the_canonical_mesh() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let mut identities: Vec<_> = (0..6).map(|_| SecretKey::generate()).collect();
    identities.sort_by_key(|identity| identity.public());
    let contacts: Vec<_> = identities
        .iter()
        .enumerate()
        .map(|(index, identity)| {
            Contact::new(
                format!("six-peer-room-{index}"),
                identity.public().to_string(),
            )
            .expect("contact invalid")
        })
        .collect();
    let peers: Vec<_> = contacts.iter().map(Contact::get_peer_id).collect();
    let peer_strings: Vec<_> = peers.iter().map(ToString::to_string).collect();
    let members = peer_strings.clone();
    let call_states: Vec<_> = (0..contacts.len())
        .map(|_| Arc::new(Mutex::new(Vec::new())))
        .collect();
    let mut clients = Vec::with_capacity(contacts.len());

    for (identity, states) in identities.into_iter().zip(call_states.iter().cloned()) {
        clients.push(
            build_client(
                relay_map,
                identity,
                vec![],
                &codec_config,
                MockAudioHost::new(
                    MockAudioInput::default(),
                    DEFAULT_SAMPLE_RATE,
                    MockAudioOutput,
                    DEFAULT_SAMPLE_RATE,
                ),
                states,
            )
            .await,
        );
    }

    for client in &clients {
        client
            .telepathy
            .join_room(members.clone())
            .await
            .expect("client should join six-peer room");
    }

    for (index, client) in clients.iter().enumerate() {
        for (other_index, peer) in peer_strings.iter().enumerate() {
            if index != other_index {
                wait_for_room_join_count(&call_states[index], peer, 1).await;
            }
        }
        for (other_index, peer) in peers.iter().enumerate() {
            assert_eq!(
                client.telepathy.session_id(peer).await.is_some(),
                index != other_index,
                "each six-peer member should retain exactly the other canonical sessions"
            );
        }
    }
    wait_for_no_extra_room_leave(
        &call_states[0],
        &peer_strings[1],
        0,
        Duration::from_millis(500),
    )
    .await;
    sleep(Duration::from_millis(500)).await;
    for (index, states) in call_states.iter().enumerate() {
        let snapshot = call_state_snapshot(states);
        for (other_index, peer) in peer_strings.iter().enumerate() {
            if index != other_index {
                assert_eq!(room_join_count(&snapshot, peer), 1);
                assert_eq!(room_leave_count(&snapshot, peer), 0);
            }
        }
    }

    for client in &clients {
        client.telepathy.end_call().await;
    }
    for (client, peer) in clients.iter().zip(peer_strings.iter()) {
        wait_for_slot_idle(client, peer).await;
        client.telepathy.shutdown().await;
    }
}
