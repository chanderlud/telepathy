use crate::harness::{
    CallbackCapturingAudioHost, DEFAULT_SAMPLE_RATE, OutputOpenGate, PendingAcceptProbe,
    RoomEventKind, StreamErrorProbe, TwoClientShutdownGuard, assert_room_event_sequence,
    assert_room_rejoin_sequence, assert_slot_remains_outside_direct_call_states, build_client,
    build_client_with_accept_probe, call_state_snapshot, init_test_tracing, room_leave_count,
    shared_relay_map, sorted_room_members, wait_for_no_extra_room_leave, wait_for_room_join_count,
    wait_for_room_leave_count, wait_for_sessions, wait_for_slot_idle, wait_for_slot_room_call,
};
use iroh::SecretKey;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact};

/// A bare start permit names no pending outgoing call. It must not dial Alice as a direct
/// call after the hang-up, however briefly, or block the next join.
#[tokio::test(flavor = "multi_thread")]
async fn aborted_room_admission_discards_latched_start_call_permit() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("Amélie Laurent".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("Björn Ødegaard".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id().to_string();
    let members = sorted_room_members(&contact_a, &contact_b);

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let output_gate_b = OutputOpenGate::default();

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
        CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
            .with_output_open_gate(output_gate_b.clone()),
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

    let (join_a, join_b) = tokio::join!(
        client_a.telepathy.join_room(members.clone()),
        client_b.telepathy.join_room(members.clone()),
    );
    join_a.expect("alice should join the room");
    join_b.expect("bob should join the room");
    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;
    // Bob's controller waits for the speaker before it admits the leg, so Bob's
    // session handshake is waiting on admission.
    let entered = output_gate_b.clone();
    tokio::task::spawn_blocking(move || entered.wait_until_entered())
        .await
        .unwrap();

    let b_session_for_a = client_b
        .telepathy
        .session(&contact_a.get_peer_id())
        .await
        .expect("bob should have a session for alice while in the room");
    b_session_for_a.start_call.notify_one();
    // Every acquisition bumps the generation and a release keeps it, so an unchanged one
    // also rules out a dial too brief for the state sampler to see.
    let room_slot_b = client_b.telepathy.call_slot().snapshot();
    assert_eq!(room_slot_b.state, CallSlotState::RoomCall);

    tokio::time::timeout(Duration::from_secs(10), client_b.telepathy.end_call())
        .await
        .expect("bob's end_call returns while his speaker still opens");
    output_gate_b.release();

    assert_slot_remains_outside_direct_call_states(
        &client_b,
        &contact_a.get_peer_id(),
        "bob",
        Duration::from_secs(2),
    )
    .await;
    let idle_slot_b = client_b.telepathy.call_slot().snapshot();
    assert_eq!(
        (idle_slot_b.state, idle_slot_b.generation),
        (CallSlotState::Idle, room_slot_b.generation),
        "nothing may claim bob's slot after he abandons the room; \
         room={room_slot_b:?} after={idle_slot_b:?}"
    );
    let states_b = call_state_snapshot(&call_states_b);
    assert!(
        !states_b
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(..))),
        "bob must not dial alice directly after abandoning the room admission; \
         got states={states_b:?}"
    );

    client_b
        .telepathy
        .join_room(members)
        .await
        .expect("bob should rejoin once his abandoned room has released the slot");
    // Bob's first admission was abandoned before RoomJoin, so his only
    // RoomJoin for alice comes from the rejoin.
    wait_for_room_join_count(&call_states_b, &peer_a, 1).await;
    wait_for_room_join_count(&call_states_a, &peer_b, 2).await;

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_end_releases_slot_and_allows_rejoin() {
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
        .expect("client a should join room (first)");
    client_b
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client b should join room (first)");
    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 1).await;
    let first_generation_a = client_a
        .telepathy
        .current_room_generation()
        .await
        .expect("client_a should have RoomState after first join");
    let first_generation_b = client_b
        .telepathy
        .current_room_generation()
        .await
        .expect("client_b should have RoomState after first join");

    // A bare start permit names no pending outgoing call, so the idle loop must discard
    // it.
    let a_session_for_b = client_a
        .telepathy
        .session(&contact_b.get_peer_id())
        .await
        .expect("client_a should have a session for contact_b while in the room");
    a_session_for_b.start_call.notify_one();
    let b_session_for_a = client_b
        .telepathy
        .session(&contact_a.get_peer_id())
        .await
        .expect("client_b should have a session for contact_a while in the room");
    b_session_for_a.start_call.notify_one();

    client_a.telepathy.end_call().await;
    // Otherwise B's own end_call races A's goodbye, and B reports A's departure only when
    // the goodbye wins.
    wait_for_room_leave_count(&call_states_b, &peer_a, 1).await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a).await;
    wait_for_slot_idle(&client_b, &peer_b).await;
    let after_end_a = client_a.telepathy.current_room_generation().await.is_none();
    let after_end_b = client_b.telepathy.current_room_generation().await.is_none();
    assert!(
        after_end_a,
        "client_a room_state should be cleared after end_call; a stale controller would still be holding the entry"
    );
    assert!(
        after_end_b,
        "client_b room_state should be cleared after end_call; a stale controller would still be holding the entry"
    );

    assert_slot_remains_outside_direct_call_states(
        &client_a,
        &contact_b.get_peer_id(),
        "client_a",
        Duration::from_secs(2),
    )
    .await;
    assert_slot_remains_outside_direct_call_states(
        &client_b,
        &contact_a.get_peer_id(),
        "client_b",
        Duration::from_secs(2),
    )
    .await;

    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client a should re-join room");
    client_b
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client b should re-join room");
    wait_for_room_join_count(&call_states_a, &peer_b, 2).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 2).await;
    let second_generation_a = client_a
        .telepathy
        .current_room_generation()
        .await
        .expect("client_a should have RoomState after re-join");
    let second_generation_b = client_b
        .telepathy
        .current_room_generation()
        .await
        .expect("client_b should have RoomState after re-join");
    assert!(
        second_generation_a > first_generation_a,
        "re-join should bump the room generation; first={first_generation_a}, second={second_generation_a}"
    );
    assert!(
        second_generation_b > first_generation_b,
        "re-join should bump the room generation; first={first_generation_b}, second={second_generation_b}"
    );

    // B's single Leave is A's departure observed above.
    wait_for_no_extra_room_leave(&call_states_a, &peer_b, 0, Duration::from_secs(3)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_a, 1, Duration::from_secs(3)).await;

    let states_a = call_state_snapshot(&call_states_a);
    let states_b = call_state_snapshot(&call_states_b);
    assert_eq!(
        room_leave_count(&states_a, &peer_b),
        0,
        "client a should not observe a RoomLeave for client b across the end_call -> join_room cycle; got states={states_a:?}"
    );
    // A's own hang-up is a local slot transition and emits no `RoomLeave`.
    assert_room_event_sequence(
        &states_a,
        &peer_b,
        [RoomEventKind::Join, RoomEventKind::Join],
    );
    assert_room_event_sequence(
        &states_b,
        &peer_a,
        [
            RoomEventKind::Join,
            RoomEventKind::Leave,
            RoomEventKind::Join,
        ],
    );

    shutdown_guard.disarm();
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_room_end_immediately_rejoins_without_direct_negotiation() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let key_c = SecretKey::generate();
    let contact_a = Contact::new("rejoin-race-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("rejoin-race-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let contact_c = Contact::new("rejoin-race-c".to_string(), key_c.public().to_string())
        .expect("contact c invalid");
    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id().to_string();
    let peer_c = contact_c.get_peer_id().to_string();
    let mut room_members = vec![peer_a.clone(), peer_b.clone(), peer_c.clone()];
    room_members.sort();

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let call_states_c = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_a = PendingAcceptProbe::default();
    let accept_probe_b = PendingAcceptProbe::default();
    let accept_probe_c = PendingAcceptProbe::default();
    let client_a = build_client_with_accept_probe(
        relay_map,
        key_a,
        vec![contact_b.clone(), contact_c.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
        accept_probe_a.clone(),
    )
    .await;
    let client_b = build_client_with_accept_probe(
        relay_map,
        key_b,
        vec![contact_a.clone(), contact_c.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_b.clone(),
        accept_probe_b.clone(),
    )
    .await;
    let client_c = build_client_with_accept_probe(
        relay_map,
        key_c,
        vec![contact_a.clone(), contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_c.clone(),
        accept_probe_c.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_a.telepathy.start_session(&contact_c).await;
    client_b.telepathy.start_session(&contact_a).await;
    client_b.telepathy.start_session(&contact_c).await;
    client_c.telepathy.start_session(&contact_a).await;
    client_c.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    wait_for_sessions(&client_a, &contact_c, &client_c, &contact_a).await;
    wait_for_sessions(&client_b, &contact_c, &client_c, &contact_b).await;

    let (join_a, join_b, join_c) = tokio::join!(
        client_a.telepathy.join_room(room_members.clone()),
        client_b.telepathy.join_room(room_members.clone()),
        client_c.telepathy.join_room(room_members.clone()),
    );
    join_a.expect("client a should establish the initial room mesh");
    join_b.expect("client b should establish the initial room mesh");
    join_c.expect("client c should establish the initial room mesh");
    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;
    wait_for_room_join_count(&call_states_a, &peer_c, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_c, 1).await;
    wait_for_room_join_count(&call_states_c, &peer_a, 1).await;
    wait_for_room_join_count(&call_states_c, &peer_b, 1).await;

    // Rejoin as soon as every slot is released. A stale reconcile that latched a direct
    // start permit would make one of the joins fail with CallAlreadyActive.
    tokio::join!(
        client_a.telepathy.end_call(),
        client_b.telepathy.end_call(),
        client_c.telepathy.end_call(),
    );
    let (rejoin_a, rejoin_b, rejoin_c) = tokio::join!(
        client_a.telepathy.join_room(room_members.clone()),
        client_b.telepathy.join_room(room_members.clone()),
        client_c.telepathy.join_room(room_members),
    );
    rejoin_a.expect("client a should immediately rejoin after concurrent room teardown");
    rejoin_b.expect("client b should immediately rejoin after concurrent room teardown");
    rejoin_c.expect("client c should immediately rejoin after concurrent room teardown");

    wait_for_room_join_count(&call_states_a, &peer_b, 2).await;
    wait_for_room_join_count(&call_states_a, &peer_c, 2).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 2).await;
    wait_for_room_join_count(&call_states_b, &peer_c, 2).await;
    wait_for_room_join_count(&call_states_c, &peer_a, 2).await;
    wait_for_room_join_count(&call_states_c, &peer_b, 2).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    wait_for_sessions(&client_a, &contact_c, &client_c, &contact_a).await;
    wait_for_sessions(&client_b, &contact_c, &client_c, &contact_b).await;
    wait_for_slot_room_call(&client_a, "client a after immediate room rejoin").await;
    wait_for_slot_room_call(&client_b, "client b after immediate room rejoin").await;
    wait_for_slot_room_call(&client_c, "client c after immediate room rejoin").await;

    assert_eq!(
        accept_probe_a.opened.load(Relaxed),
        0,
        "client a must not receive a ghost direct-call prompt"
    );
    assert_eq!(
        accept_probe_b.opened.load(Relaxed),
        0,
        "client b must not receive a ghost direct-call prompt"
    );
    assert_eq!(
        accept_probe_c.opened.load(Relaxed),
        0,
        "client c must not receive a ghost direct-call prompt"
    );

    let states_a = call_state_snapshot(&call_states_a);
    let states_b = call_state_snapshot(&call_states_b);
    let states_c = call_state_snapshot(&call_states_c);
    for (label, states) in [
        ("client a", &states_a),
        ("client b", &states_b),
        ("client c", &states_c),
    ] {
        assert!(
            !states
                .iter()
                .any(|state| matches!(state, CallState::CallEnded(_, _))),
            "{label} must not observe a direct-call timeout or terminal state; states={states:?}"
        );
    }
    assert_room_rejoin_sequence(&states_a, &peer_b);
    assert_room_rejoin_sequence(&states_a, &peer_c);
    assert_room_rejoin_sequence(&states_b, &peer_a);
    assert_room_rejoin_sequence(&states_b, &peer_c);
    assert_room_rejoin_sequence(&states_c, &peer_a);
    assert_room_rejoin_sequence(&states_c, &peer_b);

    tokio::join!(
        client_a.telepathy.end_call(),
        client_b.telepathy.end_call(),
        client_c.telepathy.end_call(),
    );
    wait_for_slot_idle(&client_a, &peer_a).await;
    wait_for_slot_idle(&client_b, &peer_b).await;
    wait_for_slot_idle(&client_c, &peer_c).await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
    client_c.telepathy.shutdown().await;
}
