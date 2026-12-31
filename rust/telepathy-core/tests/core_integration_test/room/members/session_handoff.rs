use crate::harness::{
    DEFAULT_SAMPLE_RATE, RoomEventKind, assert_room_event_sequence, build_client,
    call_state_snapshot, init_test_tracing, room_leave_count, shared_relay_map,
    sorted_room_members, wait_for_initial_sessions, wait_for_log_line,
    wait_for_no_extra_room_leave, wait_for_room_join_count, wait_for_sessions, wait_for_slot_idle,
    wait_for_slot_room_call, wait_for_stable_session_pair,
};
use iroh::SecretKey;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CodecConfig, Contact, SessionStatus};
use tokio::time::sleep;

#[tokio::test(flavor = "multi_thread")]
async fn room_session_collision_handoff_keeps_membership_until_replacement_is_admitted() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    // An incoming replacement wins only when the local peer sorts last.
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() > key_b.public() {
            break (key_a, key_b);
        }
    };
    let cancelled_replacement_key = key_b.clone();
    let admitted_replacement_key = key_b.clone();
    let contact_a = Contact::new(
        "handoff-room-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "handoff-room-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_a_str = peer_a.to_string();
    let peer_b_str = peer_b.to_string();
    let room_members = sorted_room_members(&contact_a, &contact_b);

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
        call_states_b,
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
        .join_room(room_members.clone())
        .await
        .expect("client b should join room");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 1).await;

    let old_session_id = client_a
        .telepathy
        .session_id(&peer_b)
        .await
        .expect("client a should have the admitted room session");

    // This replacement wins the collision but never negotiates the room. When it shuts
    // down, the admitted session must be restored.
    let cancelled_replacement = build_client(
        relay_map,
        cancelled_replacement_key,
        vec![contact_a.clone()],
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
    cancelled_replacement
        .telepathy
        .start_session(&contact_a)
        .await;

    wait_for_stable_session_pair(
        &client_a,
        &peer_b,
        &cancelled_replacement,
        &peer_a,
        Some(old_session_id),
    )
    .await;
    assert_eq!(
        room_leave_count(&call_state_snapshot(&call_states_a), &peer_b_str),
        0,
        "the old room connection must remain effective while the replacement is unadmitted"
    );
    cancelled_replacement.telepathy.shutdown().await;

    wait_for_stable_session_pair(&client_a, &peer_b, &client_b, &peer_a, None).await;
    assert_eq!(
        client_a.telepathy.session_id(&peer_b).await,
        Some(old_session_id),
        "a cancelled replacement must restore the admitted old room session"
    );
    wait_for_no_extra_room_leave(&call_states_a, &peer_b_str, 0, Duration::from_secs(1)).await;

    // The old transport stays in use until this replacement is admitted, so there is a
    // second Join and no Leave.
    let admitted_replacement = build_client(
        relay_map,
        admitted_replacement_key,
        vec![],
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
    admitted_replacement
        .telepathy
        .join_room(room_members)
        .await
        .expect("replacement should join room");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 2).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_b_str, 0, Duration::from_secs(1)).await;
    assert_room_event_sequence(
        &call_state_snapshot(&call_states_a),
        &peer_b_str,
        [RoomEventKind::Join, RoomEventKind::Join],
    );

    admitted_replacement.telepathy.end_call().await;
    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    wait_for_slot_idle(&admitted_replacement, &peer_b_str).await;
    admitted_replacement.telepathy.shutdown().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn active_room_retains_same_identity_candidate_until_predecessor_finishes() {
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
    let replacement_key_b = key_b.clone();
    let contact_a = Contact::new(
        "stale-room-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "stale-room-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_a_str = peer_a.to_string();
    let peer_b_str = peer_b.to_string();
    let room_members = sorted_room_members(&contact_a, &contact_b);
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_old_b = Arc::new(Mutex::new(Vec::new()));
    let call_states_replacement_b = Arc::new(Mutex::new(Vec::new()));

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
    let old_client_b = build_client(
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
        call_states_old_b,
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    old_client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &old_client_b, &contact_a).await;
    let (join_a, join_b) = tokio::join!(
        client_a.telepathy.join_room(room_members.clone()),
        old_client_b.telepathy.join_room(room_members.clone()),
    );
    join_a.expect("client_a should join the room");
    join_b.expect("old client_b should join the room");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 1).await;

    let predecessor_id = client_a
        .telepathy
        .session_id(&peer_b)
        .await
        .expect("client_a should register the admitted predecessor");

    let replacement_client_b = build_client(
        relay_map,
        replacement_key_b,
        vec![contact_a.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_replacement_b,
    )
    .await;
    replacement_client_b
        .telepathy
        .start_session(&contact_a)
        .await;
    replacement_client_b
        .session_status_probe
        .wait_for(
            peer_a.as_bytes(),
            SessionStatus::Connected {
                relayed: false,
                remote_address: String::new(),
            },
        )
        .await;

    assert_eq!(
        client_a.telepathy.session_id(&peer_b).await,
        Some(predecessor_id),
        "the active-room candidate must wait while the admitted predecessor remains live"
    );

    old_client_b.telepathy.shutdown().await;

    // The Connected status can come long before the deferred candidate is promoted, so
    // poll the session itself.
    let promoted = async {
        loop {
            let current = client_a.telepathy.session_id(&peer_b).await;
            if current != Some(predecessor_id) {
                return;
            }
            sleep(Duration::from_millis(25)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(60), promoted)
        .await
        .unwrap_or_else(|_| {
            panic!("the active-room candidate should replace the dead predecessor")
        });

    replacement_client_b
        .telepathy
        .join_room(room_members)
        .await
        .expect("the replacement should rejoin through the promoted session");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 2).await;
    wait_for_slot_room_call(&client_a, "client_a after stale room handoff").await;

    replacement_client_b.telepathy.end_call().await;
    client_a.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    wait_for_slot_idle(&replacement_client_b, &peer_b_str).await;
    replacement_client_b.telepathy.shutdown().await;
    client_a.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_replacement_map_mismatch_tears_down_deferred_predecessor() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() > key_b.public() {
            break (key_a, key_b);
        }
    };
    let replacement_key = key_b.clone();
    let newest_key = key_b.clone();
    let contact_a = Contact::new(
        "predecessor-teardown-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "predecessor-teardown-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_a_str = peer_a.to_string();
    let peer_b_str = peer_b.to_string();
    let room_members = sorted_room_members(&contact_a, &contact_b);
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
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
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;

    client_b.telepathy.start_session(&contact_a).await;
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    let (join_a, join_b) = tokio::join!(
        client_a.telepathy.join_room(room_members.clone()),
        client_b.telepathy.join_room(room_members.clone()),
    );
    join_a.expect("client a should join the room");
    join_b.expect("client b should join the room");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 1).await;

    let predecessor = client_a
        .telepathy
        .session(&peer_b)
        .await
        .expect("client a should have the admitted predecessor session");
    let predecessor_id = predecessor.id();

    // Given: a real incoming replacement wins the collision while the predecessor is admitted.
    let replacement_client = build_client(
        relay_map,
        replacement_key,
        vec![contact_a.clone()],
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
    replacement_client.telepathy.start_session(&contact_a).await;
    wait_for_stable_session_pair(
        &client_a,
        &peer_b,
        &replacement_client,
        &peer_a,
        Some(predecessor_id),
    )
    .await;

    let replacement = client_a
        .telepathy
        .session(&peer_b)
        .await
        .expect("client a should install the collision-winning replacement");
    let replacement_id = replacement.id();
    let predecessor_weak = Arc::downgrade(&predecessor);
    let replacement_weak = Arc::downgrade(&replacement);
    drop(replacement);
    drop(predecessor);

    let newest_client = build_client(
        relay_map,
        newest_key,
        vec![contact_a.clone()],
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
    newest_client.telepathy.start_session(&contact_a).await;
    wait_for_stable_session_pair(
        &client_a,
        &peer_b,
        &newest_client,
        &peer_a,
        Some(replacement_id),
    )
    .await;
    let newest_id = client_a.telepathy.session_id(&peer_b).await.unwrap();
    assert_ne!(newest_id, predecessor_id);

    assert_eq!(
        room_leave_count(&call_state_snapshot(&call_states_a), &peer_b_str),
        0
    );
    let remote_predecessor = client_b.telepathy.session_id(&peer_a).await.unwrap();
    assert!(predecessor_weak.upgrade().is_some());

    // Keep the original room member from reconnecting while we check its old leg.
    client_b.session_status_probe.park_connecting();
    replacement_client.telepathy.shutdown().await;
    wait_for_log_line(
        &["session_cleaned_up", &replacement_id.to_string()],
        "the middle session must exit while the third session owns the directory",
    )
    .await;
    wait_for_log_line(
        &["session_cleaned_up", &remote_predecessor.to_string()],
        "the displaced middle session must tear down the original room transport",
    )
    .await;
    assert_eq!(client_b.telepathy.session_id(&peer_a).await, None);
    assert_eq!(
        client_a.telepathy.session_id(&peer_b).await,
        Some(newest_id)
    );

    newest_client
        .telepathy
        .join_room(room_members)
        .await
        .expect("third transport should admit the same room member");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 2).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut poll = tokio::time::interval(Duration::from_millis(25));
        while predecessor_weak.upgrade().is_some() || replacement_weak.upgrade().is_some() {
            poll.tick().await;
        }
    })
    .await
    .expect("both displaced sessions should be released after admission");
    assert_eq!(
        client_a.telepathy.session_id(&peer_b).await,
        Some(newest_id)
    );

    newest_client.telepathy.end_call().await;
    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    client_b.session_status_probe.release_connecting();
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    newest_client.telepathy.shutdown().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
