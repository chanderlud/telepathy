use crate::harness::{
    CallbackCapturingAudioHost, CallbackSpec, DEFAULT_SAMPLE_RATE, OutputOpenGate, RoomEventKind,
    ScriptedControl, ScriptedPeer, StreamErrorProbe, TwoClientShutdownGuard,
    assert_room_event_sequence, build_client, build_client_with, call_state_snapshot,
    init_test_tracing, log_lines_containing, room_join_count, room_leave_count, shared_relay_map,
    sorted_room_members, wait_for_log_line_count, wait_for_no_extra_room_leave,
    wait_for_room_join_count, wait_for_room_leave_count, wait_for_sessions, wait_for_slot_idle,
};
use crate::room::scripted_member::{room_hash, room_offer};
use iroh::SecretKey;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CodecConfig, Contact};

/// Alice leaves the room and joins it again while Bob's speaker for her still opens. His
/// session reads her goodbye and answers her next offer, so she has him back with the
/// speaker still held. Bob then hangs up and joins again as well.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_left_while_its_speaker_opened_is_answered_when_it_joins_again() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new(
        "stale-goodbye-alice".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new("stale-goodbye-bob".to_string(), key_b.public().to_string())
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
    join_a.expect("alice should join the initial room");
    join_b.expect("bob should join the initial room");
    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;
    let entered = output_gate_b.clone();
    tokio::task::spawn_blocking(move || entered.wait_until_entered())
        .await
        .unwrap();

    // Alice's session must finish her first handshake before she rejoins. Its next idle
    // wait shows that.
    let alice_idle_markers = &["session_waiting_for_event", &peer_b];
    let alice_idle_count = log_lines_containing(alice_idle_markers).len();
    client_a.telepathy.end_call().await;
    wait_for_log_line_count(
        alice_idle_markers,
        alice_idle_count + 1,
        "alice's session must return to idle after her gen-1 handshake teardown",
    )
    .await;

    client_a
        .telepathy
        .join_room(members.clone())
        .await
        .expect("alice should immediately rejoin after ending the room");
    // Bob's room is the one she left, and his session answers for it.
    wait_for_room_join_count(&call_states_a, &peer_b, 2).await;

    // The controller hears the hang-up while the speaker still opens, before it admits
    // the leg.
    tokio::time::timeout(Duration::from_secs(10), client_b.telepathy.end_call())
        .await
        .expect("bob's end_call returns while his speaker still opens");
    output_gate_b.release();
    client_b
        .telepathy
        .join_room(members)
        .await
        .expect("bob should immediately rejoin after ending the room");

    wait_for_room_join_count(&call_states_a, &peer_b, 3).await;
    // Bob's first room admitted none of Alice's legs, because its speaker never opened,
    // so his only RoomJoin for her comes from his second room.
    wait_for_room_join_count(&call_states_b, &peer_a, 1).await;

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_peer_leave_and_rejoin_reestablishes_mesh() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let key_c = SecretKey::generate();
    let contact_a = Contact::new("room-client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("room-client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let contact_c = Contact::new("room-client-c".to_string(), key_c.public().to_string())
        .expect("contact c invalid");

    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id().to_string();
    let peer_c = contact_c.get_peer_id().to_string();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let call_states_c = Arc::new(Mutex::new(Vec::new()));

    let mut room_members = vec![peer_a.clone(), peer_b.clone(), peer_c.clone()];
    room_members.sort();

    let client_a = build_client(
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
    )
    .await;

    let client_b = build_client(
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
    )
    .await;

    let client_c = build_client_with(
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
        CallbackSpec::default(),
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
    client_c
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client c should join room");

    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;
    wait_for_room_join_count(&call_states_a, &peer_c, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_c, 1).await;
    wait_for_room_join_count(&call_states_c, &peer_a, 1).await;
    wait_for_room_join_count(&call_states_c, &peer_b, 1).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_b, 0, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_c, 0, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_a, 0, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_c, 0, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_c, &peer_a, 0, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_c, &peer_b, 0, Duration::from_secs(1)).await;

    client_c.telepathy.end_call().await;
    wait_for_slot_idle(&client_c, &peer_c).await;
    wait_for_room_leave_count(&call_states_a, &peer_c, 1).await;
    wait_for_room_leave_count(&call_states_b, &peer_c, 1).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_c, 1, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_c, 1, Duration::from_secs(1)).await;

    let after_leave_a = call_state_snapshot(&call_states_a);
    let after_leave_b = call_state_snapshot(&call_states_b);
    assert_eq!(
        room_leave_count(&after_leave_a, &peer_c),
        1,
        "client a should observe exactly one RoomLeave(C) after C's end_call; got states={after_leave_a:?}"
    );
    assert_eq!(
        room_leave_count(&after_leave_b, &peer_c),
        1,
        "client b should observe exactly one RoomLeave(C) after C's end_call; got states={after_leave_b:?}"
    );

    // Removing A retires C's session with A, so the new `Join` arrives on a
    // new connection, with a different `connection_id` from the old `Leave`.
    client_c.is_active.store(false, Relaxed);
    client_c.remove_contact(&contact_a).await;
    client_c.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_c, &contact_a, &client_a, &contact_c).await;
    wait_for_sessions(&client_c, &contact_b, &client_b, &contact_c).await;
    client_c
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client c should re-join room");
    wait_for_room_join_count(&call_states_a, &peer_c, 2).await;
    wait_for_room_join_count(&call_states_b, &peer_c, 2).await;
    // 3-second window catches a stale `Leave` from the previous transport that
    // races the new `Join` handler.
    wait_for_no_extra_room_leave(&call_states_a, &peer_c, 1, Duration::from_secs(3)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_c, 1, Duration::from_secs(3)).await;

    let states_a = call_state_snapshot(&call_states_a);
    let states_b = call_state_snapshot(&call_states_b);
    assert_eq!(
        room_leave_count(&states_a, &peer_c),
        1,
        "client a should observe exactly one RoomLeave(C) across leave+rejoin; got states={states_a:?}"
    );
    assert_eq!(
        room_leave_count(&states_b, &peer_c),
        1,
        "client b should observe exactly one RoomLeave(C) across leave+rejoin; got states={states_b:?}"
    );
    assert_room_event_sequence(
        &states_a,
        &peer_c,
        [
            RoomEventKind::Join,
            RoomEventKind::Leave,
            RoomEventKind::Join,
        ],
    );
    assert_room_event_sequence(
        &states_b,
        &peer_c,
        [
            RoomEventKind::Join,
            RoomEventKind::Leave,
            RoomEventKind::Join,
        ],
    );

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
    client_c.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_goodbye_rearms_a_persistent_session_for_peer_rejoin() {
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
    let contact_a = Contact::new("goodbye-room-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("goodbye-room-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_a_str = peer_a.to_string();
    let peer_b_str = peer_b.to_string();
    let members = sorted_room_members(&contact_a, &contact_b);
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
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
    let (join_a, join_b) = tokio::join!(
        client_a.telepathy.join_room(members.clone()),
        client_b.telepathy.join_room(members.clone()),
    );
    join_a.expect("client a should join room");
    join_b.expect("client b should join room");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a_str, 1).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_b_str, 0, Duration::from_millis(500)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_a_str, 0, Duration::from_millis(500)).await;
    assert_eq!(
        room_join_count(&call_state_snapshot(&call_states_a), &peer_b_str),
        1
    );
    assert_eq!(
        room_join_count(&call_state_snapshot(&call_states_b), &peer_a_str),
        1
    );

    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    wait_for_room_leave_count(&call_states_a, &peer_b_str, 1).await;
    assert!(
        client_a.telepathy.session(&peer_b).await.is_some(),
        "client a should retain the direct session after room goodbye"
    );

    client_b
        .telepathy
        .join_room(members)
        .await
        .expect("client b should rejoin the room");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 2).await;
    wait_for_room_join_count(&call_states_b, &peer_a_str, 2).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_b_str, 1, Duration::from_millis(500)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_a_str, 0, Duration::from_millis(500)).await;
    assert_eq!(
        room_join_count(&call_state_snapshot(&call_states_a), &peer_b_str),
        2
    );
    assert_eq!(
        room_join_count(&call_state_snapshot(&call_states_b), &peer_a_str),
        2
    );

    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// The member gives up on its offer while the answer is still on its way, and offers the
/// room again later. The room that let it in has to notice, or it would show a member that
/// is gone and leave every later offer unanswered.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_withdraws_an_accepted_offer_leaves_and_can_join_again() {
    const FIRST: u64 = 0x2700_0000_0000_0001;
    const SECOND: u64 = 0x2700_0000_0000_0002;
    init_test_tracing();
    let mut keys = [SecretKey::generate(), SecretKey::generate()];
    // The user yields when its own offer crosses one of the member.
    keys.sort_by_key(SecretKey::public);
    let [user_key, member_key] = keys;
    let (user, member) = (user_key.public(), member_key.public());
    let contact = Contact::new("Noor El-Amin".to_string(), member.to_string()).unwrap();
    let states = Arc::new(Mutex::new(Vec::new()));
    let client = build_client(
        shared_relay_map(),
        user_key,
        vec![contact],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        states.clone(),
    )
    .await;
    let mut peer = ScriptedPeer::dial(shared_relay_map(), member_key, user).await;
    client
        .telepathy
        .join_room(vec![user.to_string(), member.to_string()])
        .await
        .unwrap();
    let hash = room_hash(&[user, member]);
    let member = member.to_string();
    peer.send(room_offer(hash, FIRST)).await;
    wait_for_room_join_count(&states, &member, 1).await;

    // Only the offer that let the member in counts.
    peer.withdraw_unknown_offer(SECOND).await;
    peer.send(ScriptedControl::KeepAlive).await;
    wait_for_no_extra_room_leave(&states, &member, 0, Duration::from_millis(300)).await;
    peer.send(ScriptedControl::Withdraw { offer_id: FIRST })
        .await;
    wait_for_room_leave_count(&states, &member, 1).await;

    peer.send(room_offer(hash, SECOND)).await;
    wait_for_room_join_count(&states, &member, 2).await;
    client.telepathy.shutdown().await;
}
