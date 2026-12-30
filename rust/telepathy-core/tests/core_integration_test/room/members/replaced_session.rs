use crate::harness::{
    CallbackCapturingAudioHost, DEFAULT_SAMPLE_RATE, OutputOpenGate, StreamErrorProbe,
    build_client, call_state_snapshot, init_test_tracing, log_lines_containing, room_join_count,
    shared_relay_map, sorted_room_members, wait_for_room_join_count, wait_for_sessions,
    wait_for_stable_session_pair,
};
use iroh::SecretKey;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CodecConfig, Contact};

/// ROOMX-03: the new session has not joined, so the room must not show the member as
/// present.
#[tokio::test(flavor = "multi_thread")]
async fn roomx_03_a_session_replaced_while_its_speaker_opens_is_not_admitted() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec = CodecConfig::new(true, true, 5.0);
    let (key_a, key_b) = loop {
        let local = SecretKey::generate();
        let member = SecretKey::generate();
        if local.public() > member.public() {
            break (local, member);
        }
    };
    let contact_a = Contact::new("Amara Osei".into(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Søren Ødegård".into(), key_b.public().to_string()).unwrap();
    let peer_b = contact_b.get_peer_id();
    let room = sorted_room_members(&contact_a, &contact_b);
    let states = Arc::new(Mutex::new(Vec::new()));
    let gate = OutputOpenGate::default();
    let host = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
        .with_output_open_gate(gate.clone());
    let local = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec,
        host,
        states.clone(),
    )
    .await;
    let member = build_client(
        relay_map,
        key_b.clone(),
        vec![contact_a.clone()],
        &codec,
        MockAudioHost::<MockAudioInput, MockAudioOutput>::default(),
        Default::default(),
    )
    .await;
    local.telepathy.start_session(&contact_b).await;
    member.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&local, &contact_b, &member, &contact_a).await;
    let joining = local.telepathy.session_id(&peer_b).await.unwrap();

    local.telepathy.join_room(room.clone()).await.unwrap();
    member.telepathy.join_room(room.clone()).await.unwrap();
    let parked = gate.clone();
    tokio::task::spawn_blocking(move || parked.wait_until_entered())
        .await
        .unwrap();

    let replacement = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec,
        MockAudioHost::<MockAudioInput, MockAudioOutput>::default(),
        Default::default(),
    )
    .await;
    replacement.telepathy.start_session(&contact_a).await;
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let current = local.telepathy.session_id(&peer_b).await;
            if current.is_some_and(|id| id != joining) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the replacement becomes the current session");
    assert_eq!(
        room_join_count(&call_state_snapshot(&states), &peer_b.to_string()),
        0
    );
    gate.release();
    let member_id = peer_b.to_string();
    let joins = || room_join_count(&call_state_snapshot(&states), &member_id);
    let handled = async {
        while joins() == 0
            && log_lines_containing(&["room_join_replaced_during_setup", &member_id]).is_empty()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), handled)
        .await
        .expect("the room answers the replaced session's join");
    let admitted = joins();
    replacement.telepathy.join_room(room).await.unwrap();
    wait_for_room_join_count(&states, &peer_b.to_string(), 1).await;
    replacement.telepathy.shutdown().await;
    member.telepathy.shutdown().await;
    local.telepathy.shutdown().await;
    assert_eq!(admitted, 0, "the replaced session was admitted");
}

/// A session reports its connection when that changes, and again when it becomes the
/// contact's session once more, because the frontend heard the replacement's in between.
#[tokio::test(flavor = "multi_thread")]
async fn sess_06_a_restored_room_session_reports_its_connection_again() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    // The replacement is an incoming connection, which wins only when the local peer
    // sorts after the remote one.
    let (key_a, key_b) = loop {
        let keys = (SecretKey::generate(), SecretKey::generate());
        if keys.0.public() > keys.1.public() {
            break keys;
        }
    };
    let replacement_key = key_b.clone();
    let contact_a = Contact::new("Ingrid Sørensen".into(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Tomás Ó Briain".into(), key_b.public().to_string()).unwrap();
    let (peer_a, peer_b) = (contact_a.get_peer_id(), contact_b.get_peer_id());
    let room_members = sorted_room_members(&contact_a, &contact_b);
    let host = || {
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        )
    };
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        host(),
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        host(),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .unwrap();
    client_b.telepathy.join_room(room_members).await.unwrap();
    wait_for_room_join_count(&call_states_a, &peer_b.to_string(), 1).await;
    let room_session = client_a.telepathy.session_id(&peer_b).await.unwrap();

    // The monitor samples every second. With nothing changed it has nothing to tell.
    let statuses = &client_a.session_status_probe;
    let reports = |within| statuses.wait_for_connected_count(peer_b.as_bytes(), usize::MAX, within);
    let settled = reports(Duration::from_millis(1_500)).await;
    assert!(settled >= 1, "the session reported its connection once");
    assert_eq!(
        reports(Duration::from_millis(2_500)).await,
        settled,
        "an unchanged connection must not be reported again"
    );

    let replacement = build_client(
        relay_map,
        replacement_key,
        vec![contact_a.clone()],
        &codec_config,
        host(),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    replacement.telepathy.start_session(&contact_a).await;
    wait_for_stable_session_pair(
        &client_a,
        &peer_b,
        &replacement,
        &peer_a,
        Some(room_session),
    )
    .await;
    let replaced = statuses
        .wait_for_connected_count(peer_b.as_bytes(), settled + 1, Duration::from_secs(5))
        .await;
    assert_eq!(
        replaced,
        settled + 1,
        "the replacement reports its own connection once"
    );

    replacement.telepathy.shutdown().await;
    wait_for_stable_session_pair(&client_a, &peer_b, &client_b, &peer_a, None).await;
    assert_eq!(
        client_a.telepathy.session_id(&peer_b).await,
        Some(room_session),
        "precondition: the room session has the contact's entry again"
    );
    let restored = statuses
        .wait_for_connected_count(peer_b.as_bytes(), replaced + 1, Duration::from_secs(5))
        .await;
    assert_eq!(
        restored,
        replaced + 1,
        "the restored session must report its connection again, once"
    );
    assert_eq!(
        reports(Duration::from_millis(2_500)).await,
        restored,
        "and not again while nothing changes"
    );

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
