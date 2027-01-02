use super::client_and_room_of;
use crate::harness::{
    ClientHarness, DEFAULT_SAMPLE_RATE, ScriptedControl, ScriptedFrame, ScriptedPeer, build_client,
    call_state_snapshot, init_test_tracing, room_join_count, shared_address_lookup,
    shared_relay_map, sorted_room_members, wait_for_no_extra_room_leave, wait_for_room_join_count,
    wait_for_sessions, wait_for_slot_idle, wait_for_slot_room_call,
};
use iroh::{EndpointAddr, PublicKey, SecretKey};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};
use tokio::time::sleep;

#[tokio::test(flavor = "multi_thread")]
async fn room_peer_rejection_does_not_end_active_room() {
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
    let mut room_members = vec![peer_a.clone(), peer_b.clone(), peer_c];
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
    let client_c = build_client(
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
        call_states_c,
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

    // C has live sessions but never enters the room. It rejects A and B's room
    // Hello messages while their matching room negotiations complete.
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
    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 1).await;
    wait_for_slot_room_call(&client_a, "client a after peer rejection").await;
    wait_for_slot_room_call(&client_b, "client b after peer rejection").await;

    // A rejected negotiation must not wait for its HelloAck timeout and then end the
    // room.
    sleep(Duration::from_secs(11)).await;
    wait_for_slot_room_call(&client_a, "client a after rejection timeout window").await;
    wait_for_slot_room_call(&client_b, "client b after rejection timeout window").await;
    let states_a = call_state_snapshot(&call_states_a);
    let states_b = call_state_snapshot(&call_states_b);
    assert!(
        !states_a
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(_, _))),
        "client a emitted global CallEnded after C rejected its room negotiation; states={states_a:?}"
    );
    assert!(
        !states_b
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(_, _))),
        "client b emitted global CallEnded after C rejected its room negotiation; states={states_b:?}"
    );

    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a).await;
    wait_for_slot_idle(&client_b, &peer_b).await;

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
    client_c.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reciprocal_room_joins_use_one_canonical_session_without_churn() {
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
    let contact_a = Contact::new("canonical-room-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("canonical-room-b".to_string(), key_b.public().to_string())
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
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_b.clone(),
    )
    .await;

    let (join_a, join_b) = tokio::join!(
        client_a.telepathy.join_room(members.clone()),
        client_b.telepathy.join_room(members),
    );
    join_a.expect("client a should join room");
    join_b.expect("client b should join room");

    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    wait_for_room_join_count(&call_states_a, &peer_b_str, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a_str, 1).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_b_str, 0, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_a_str, 0, Duration::from_secs(1)).await;
    assert_eq!(
        room_join_count(&call_state_snapshot(&call_states_a), &peer_b_str),
        1
    );
    assert_eq!(
        room_join_count(&call_state_snapshot(&call_states_b), &peer_a_str),
        1
    );

    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_reconciles_a_missing_session_without_another_join() {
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
    let contact_a = Contact::new("retry-room-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("retry-room-b".to_string(), key_b.public().to_string())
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
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_b.clone(),
    )
    .await;

    let (join_a, join_b) = tokio::join!(
        client_a.telepathy.join_room(members.clone()),
        client_b.telepathy.join_room(members),
    );
    join_a.expect("client a should join room");
    join_b.expect("client b should join room");
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    wait_for_room_join_count(&call_states_a, &peer_b_str, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a_str, 1).await;

    client_a.telepathy.stop_session(&contact_b).await;

    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    wait_for_room_join_count(&call_states_a, &peer_b_str, 2).await;
    wait_for_room_join_count(&call_states_b, &peer_a_str, 2).await;

    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// Only some dials run at once, so a member that never answers must not keep its place.
#[tokio::test(flavor = "multi_thread")]
async fn a_silent_room_member_is_given_up_before_its_connection_times_out() {
    // iroh gives a connection up after this long.
    const CONNECTION_TIMEOUT: Duration = Duration::from_secs(30);
    let (client, mut members) = client_and_room_of(1).await;
    let own_key: PublicKey = members[0].parse().unwrap();
    let silent = loop {
        let key = SecretKey::generate().public();
        // The member with the lower key dials.
        if key > own_key {
            break key;
        }
    };
    let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    shared_address_lookup()
        .add_endpoint_info(EndpointAddr::new(silent).with_ip_addr(socket.local_addr().unwrap()));
    members.push(silent.to_string());
    client.telepathy.join_room(members).await.unwrap();
    let status = &client.session_status_probe;
    let connecting = async {
        while status.connecting_count(silent.as_bytes()) == 0 {
            sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), connecting)
        .await
        .expect("the member is dialed");
    let given_up = tokio::time::timeout(
        CONNECTION_TIMEOUT - Duration::from_secs(5),
        status.wait_for(silent.as_bytes(), SessionStatus::Inactive),
    )
    .await;

    client.telepathy.shutdown().await;
    given_up.expect("another member could have had this dial's place");
}

#[tokio::test(flavor = "multi_thread")]
async fn room_retries_when_the_canonical_peer_starts_late() {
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
    let contact_a = Contact::new("late-room-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("late-room-b".to_string(), key_b.public().to_string())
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

    client_a
        .telepathy
        .join_room(members.clone())
        .await
        .expect("client a should join before peer b starts");
    sleep(Duration::from_millis(300)).await;

    let client_b = build_client(
        relay_map,
        key_b,
        vec![],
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
    client_b
        .telepathy
        .join_room(members)
        .await
        .expect("client b should join once it starts");

    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    wait_for_room_join_count(&call_states_a, &peer_b_str, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a_str, 1).await;

    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

async fn room_with_an_unanswered_offer() -> (
    ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    ScriptedPeer,
) {
    init_test_tracing();
    let mut keys = [SecretKey::generate(), SecretKey::generate()];
    keys.sort_by_key(SecretKey::public);
    let [user_key, member_key] = keys;
    let (user, member) = (user_key.public(), member_key.public());
    let contact = Contact::new("Amélie Dubois".to_string(), member.to_string()).unwrap();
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
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    let peer = ScriptedPeer::dial(shared_relay_map(), member_key, user).await;
    client
        .telepathy
        .join_room(vec![user.to_string(), member.to_string()])
        .await
        .unwrap();

    (client, peer)
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_a_room_withdraws_its_offer_before_the_member_answers() {
    let (client, mut peer) = room_with_an_unanswered_offer().await;
    let ScriptedControl::Hello {
        offer_id,
        room_hash: Some(_),
        ..
    } = peer.next_control().await
    else {
        panic!("expected a room offer");
    };

    client.telepathy.end_call().await;

    assert_eq!(
        peer.next_control().await,
        ScriptedControl::Withdraw { offer_id }
    );
    client.telepathy.shutdown().await;
}

/// The member has a session but is not in the room yet. Only this client's offers bring it
/// in if its own one gets lost.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_refuses_the_room_is_offered_it_again_with_a_growing_pause() {
    let (client, mut peer) = room_with_an_unanswered_offer().await;
    let stranger = SecretKey::generate().public();
    let stranger = Contact::new("Diego Ruiz".to_string(), stranger.to_string()).unwrap();
    let mut offers = 0;
    let refuse_all = async {
        loop {
            if peer.next_frame().await == ScriptedFrame::Hello {
                offers += 1;
                peer.refuse_offer_as_busy().await;
            }
        }
    };
    // Removing any contact makes the manager look at the room again.
    let reconcile = async {
        loop {
            client.remove_contact(&stranger).await;
            sleep(Duration::from_millis(50)).await;
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(refuse_all, reconcile)
    })
    .await;

    // The pauses double from 100 ms.
    assert!((3..=9).contains(&offers), "{offers} offers in 3 seconds");
    client.telepathy.shutdown().await;
}
