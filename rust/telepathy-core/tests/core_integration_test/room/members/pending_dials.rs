use crate::harness::{
    CallbackCapturingAudioHost, CallbackSpec, DEFAULT_SAMPLE_RATE, OutputOpenGate,
    PendingAcceptProbe, StreamErrorProbe, bind_scripted_peer, build_client, build_client_with,
    call_state_snapshot, init_test_tracing, log_lines_containing, shared_address_lookup,
    shared_relay_map, sorted_room_members, wait_for_initial_sessions, wait_for_log_line,
    wait_for_room_join_count, wait_for_room_leave_count, wait_for_sessions, wait_for_slot_idle,
    wait_for_slot_room_call,
};
use iroh::SecretKey;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};
use tokio::time::sleep;

#[tokio::test(flavor = "multi_thread")]
async fn room_teardown_cancels_a_pending_canonical_reconnect() {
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
    let contact_a = Contact::new("teardown-room-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("teardown-room-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_a_str = peer_a.to_string();
    let peer_b_str = peer_b.to_string();
    let members = sorted_room_members(&contact_a, &contact_b);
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
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;

    client_a
        .telepathy
        .join_room(members.clone())
        .await
        .expect("client a should join the room before peer b starts");
    // The hang-up must arrive while a reconnect dial for B is pending, so wait until the
    // first dial has failed.
    client_a
        .session_status_probe
        .wait_for(peer_b.as_bytes(), SessionStatus::Inactive)
        .await;
    client_a.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;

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
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    client_b
        .telepathy
        .join_room(members)
        .await
        .expect("client b should join after client a leaves");

    // Longer than two ticks of `ROOM_DIAL_RECONCILE_INTERVAL` (1 s).
    let stability_deadline = tokio::time::Instant::now() + Duration::from_millis(2500);
    loop {
        assert!(
            client_a.telepathy.session(&peer_b).await.is_none(),
            "client a must not reconnect after room teardown"
        );
        assert!(
            client_b.telepathy.session(&peer_a).await.is_none(),
            "client b must not receive a late room reconnection"
        );
        if tokio::time::Instant::now() >= stability_deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// The contact row offers no way to connect while it shows a dial.
#[tokio::test(flavor = "multi_thread")]
async fn leaving_a_room_ends_the_connecting_status_of_a_member_still_being_dialed() {
    init_test_tracing();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let mut keys = [SecretKey::generate(), SecretKey::generate()];
    keys.sort_by_key(SecretKey::public);
    let [key_a, key_b] = keys;
    let contact = |name: &str, key: &SecretKey| {
        Contact::new(name.to_string(), key.public().to_string()).unwrap()
    };
    let (contact_a, contact_b) = (contact("Amara Okafor", &key_a), contact("Björn", &key_b));
    let peer_b = contact_b.get_peer_id();
    let client = async |key, contacts| {
        let host = MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        );
        build_client(
            shared_relay_map(),
            key,
            contacts,
            &codec_config,
            host,
            Arc::default(),
        )
        .await
    };
    let client_a = client(key_a, vec![contact_b.clone()]).await;
    let client_b = client(key_b, vec![contact_a.clone()]).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    // Its address stays known, so a dial waits for an answer that never comes.
    client_b.telepathy.shutdown().await;
    let status = &client_a.session_status_probe;
    status
        .wait_for(peer_b.as_bytes(), SessionStatus::Inactive)
        .await;
    client_a
        .telepathy
        .join_room(sorted_room_members(&contact_a, &contact_b))
        .await
        .unwrap();
    status
        .wait_for(peer_b.as_bytes(), SessionStatus::Connecting)
        .await;

    client_a.telepathy.end_call().await;

    let over = tokio::time::timeout(
        Duration::from_secs(10),
        status.wait_for(peer_b.as_bytes(), SessionStatus::Inactive),
    )
    .await;
    client_a.telepathy.shutdown().await;
    over.expect("nothing dials the contact any more, and it still shows as connecting");
}

/// The member answers after the user has left, while the room still closes the microphone
/// and the manager has not cancelled the dial yet.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_answers_after_the_user_left_ends_its_connecting_status() {
    init_test_tracing();
    let mut keys = [SecretKey::generate(), SecretKey::generate()];
    keys.sort_by_key(SecretKey::public);
    let [key, member_key] = keys;
    let (me, member) = (key.public(), member_key.public());
    let microphone = OutputOpenGate::default();
    let client = Arc::new(
        build_client(
            shared_relay_map(),
            key,
            vec![],
            &CodecConfig::new(true, true, 5.0),
            CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
                .with_input_close_gate(microphone.clone()),
            Arc::default(),
        )
        .await,
    );
    let endpoint = bind_scripted_peer(shared_relay_map(), member_key).await;
    shared_address_lookup().add_endpoint_info(endpoint.addr());
    client
        .telepathy
        .join_room(vec![me.to_string(), member.to_string()])
        .await
        .unwrap();
    let dial = tokio::time::timeout(Duration::from_secs(10), endpoint.accept())
        .await
        .expect("the member is dialed")
        .unwrap();

    let leaving = tokio::spawn({
        let client = Arc::clone(&client);
        async move { client.telepathy.end_call().await }
    });
    let closing = microphone.clone();
    tokio::task::spawn_blocking(move || closing.wait_until_entered())
        .await
        .unwrap();
    let _ = dial.accept().unwrap().await;

    let over = tokio::time::timeout(
        Duration::from_secs(5),
        client
            .session_status_probe
            .wait_for(member.as_bytes(), SessionStatus::Inactive),
    )
    .await;
    microphone.release();
    leaving.await.unwrap();
    client.telepathy.shutdown().await;
    endpoint.close().await;
    over.expect("the dial is over, and the member still shows as connecting");
}

#[tokio::test(flavor = "multi_thread")]
async fn direct_start_terminalizes_while_room_dial_is_in_flight() {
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
    let contact_a = Contact::new("coalesced-room-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("coalesced-room-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id();
    let members = sorted_room_members(&contact_a, &contact_b);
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
        Arc::new(Mutex::new(Vec::new())),
        CallbackSpec::default(),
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
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    client_b.telepathy.shutdown().await;
    client_a
        .session_status_probe
        .wait_for(peer_b.as_bytes(), SessionStatus::Inactive)
        .await;
    client_a.session_status_probe.park_connecting();
    client_a
        .telepathy
        .join_room(members)
        .await
        .expect("client a should join while client b is offline");
    client_a
        .session_status_probe
        .wait_for(peer_b.as_bytes(), SessionStatus::Connecting)
        .await;

    client_a.telepathy.start_session(&contact_b).await;
    let direct_availability = tokio::time::timeout(
        Duration::from_secs(5),
        client_a.telepathy.start_call(&contact_b),
    )
    .await;

    client_a.session_status_probe.release_connecting();
    client_a.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a).await;
    client_a.telepathy.shutdown().await;

    let direct_result = direct_availability
        .expect("room-coalesced direct availability must terminalize through session_manager");
    assert!(
        direct_result.is_err(),
        "an offline room peer must not produce a callable session"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn room_reconcile_discards_stale_generation_after_teardown() {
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
    let contact_a = Contact::new(
        "reconcile-teardown-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "reconcile-teardown-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_a_str = peer_a.to_string();
    let peer_b_str = peer_b.to_string();
    let members = sorted_room_members(&contact_a, &contact_b);
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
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
        call_states_a.clone(),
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
        call_states_b.clone(),
        CallbackSpec {
            accept_probe: Some(accept_probe_b.clone()),
            ..Default::default()
        },
    )
    .await;

    let (join_a, join_b) = tokio::join!(
        client_a.telepathy.join_room(members.clone()),
        client_b.telepathy.join_room(members.clone()),
    );
    join_a.expect("client a should join the initial room");
    join_b.expect("client b should join the initial room");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a_str, 1).await;

    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    let old_generation = client_a.telepathy.current_room_generation().await.unwrap();
    let old_a_session = client_a.telepathy.session_id(&peer_b).await.unwrap();
    let old_b_session = client_b.telepathy.session_id(&peer_a).await.unwrap();
    let successful_dials = ["room_connect_succeeded", &peer_b_str];

    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    wait_for_room_leave_count(&call_states_a, &peer_b_str, 1).await;

    // Removing the retained session makes reconciliation launch a real dial
    // for the old generation. Leave while it runs. It may connect just before.
    client_a.telepathy.stop_session(&contact_b).await;
    client_a
        .session_status_probe
        .wait_for(peer_b.as_bytes(), SessionStatus::Connecting)
        .await;
    wait_for_log_line(
        &["session_cleaned_up", &old_b_session.to_string()],
        "the original room transport must finish on the remote",
    )
    .await;
    client_a.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    assert_eq!(client_a.telepathy.current_room_generation().await, None);

    // From here on the obsolete dial must not connect, and no session of it may stay.
    let dials_at_the_end = log_lines_containing(&successful_dials).len();
    sleep(Duration::from_millis(500)).await;
    assert_eq!(
        log_lines_containing(&successful_dials).len(),
        dials_at_the_end
    );
    assert_eq!(client_a.telepathy.session_id(&peer_b).await, None);
    assert_eq!(client_b.telepathy.session_id(&peer_a).await, None);

    let (rejoin_a, rejoin_b) = tokio::join!(
        client_a.telepathy.join_room(members.clone()),
        client_b.telepathy.join_room(members),
    );
    rejoin_a.expect("client a should immediately rejoin after the gated reconcile");
    rejoin_b.expect("client b should immediately rejoin after the gated reconcile");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 2).await;
    wait_for_room_join_count(&call_states_b, &peer_a_str, 2).await;
    wait_for_slot_room_call(&client_a, "client a after gated reconcile rejoin").await;
    wait_for_slot_room_call(&client_b, "client b after gated reconcile rejoin").await;

    assert_ne!(
        client_a.telepathy.current_room_generation().await.unwrap(),
        old_generation
    );
    assert_ne!(
        client_a.telepathy.session_id(&peer_b).await.unwrap(),
        old_a_session
    );

    assert_eq!(
        accept_probe_b.opened.load(Relaxed),
        0,
        "client b must not receive a ghost direct-call prompt"
    );
    for (label, states) in [
        ("client a", call_state_snapshot(&call_states_a)),
        ("client b", call_state_snapshot(&call_states_b)),
    ] {
        assert!(
            !states
                .iter()
                .any(|state| matches!(state, CallState::CallEnded(_, _))),
            "{label} must not observe a terminal direct-call state; states={states:?}"
        );
    }

    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
