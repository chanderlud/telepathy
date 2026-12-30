use crate::harness::{
    CallbackCapturingAudioHost, DEFAULT_SAMPLE_RATE, PendingAcceptProbe, StreamErrorProbe,
    assert_call_slot_idle, assert_no_call_ended_contains, build_client,
    build_client_with_accept_probe, call_state_snapshot, init_test_tracing, shared_relay_map,
    sorted_room_members, wait_for_call_ended_contains, wait_for_connected,
    wait_for_initial_sessions, wait_for_slot_idle,
};
use iroh::SecretKey;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CallState, CodecConfig, Contact};

#[tokio::test(flavor = "multi_thread")]
async fn setup_output_synchronous_failure_emits_call_ended() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new(
        "setup-output-fail-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "setup-output-fail-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let input_error_probe = StreamErrorProbe::new();
    let output_error_probe = StreamErrorProbe::new();
    let accept_probe_b = PendingAcceptProbe::default();

    let dialer_host =
        CallbackCapturingAudioHost::new(input_error_probe.clone(), output_error_probe.clone());
    dialer_host.fail_output_synchronously.store(true, Relaxed);

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        dialer_host,
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client_with_accept_probe(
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
        accept_probe_b.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");
    accept_probe_b.wait_opened().await;
    client_b
        .telepathy
        .start_call(&contact_a)
        .await
        .expect("bob should accept the call");

    wait_for_call_ended_contains(&call_states_a, "Audio device error", false, "alice").await;

    let states_a = call_state_snapshot(&call_states_a);
    let ended_count = states_a
        .iter()
        .filter(|state| matches!(state, CallState::CallEnded(_, _)))
        .count();
    assert_eq!(
        ended_count, 1,
        "expected exactly one CallEnded on the dialer; states were {states_a:?}"
    );
    assert!(
        states_a
            .iter()
            .all(|state| !matches!(state, CallState::Connected)),
        "dialer must never reach Connected when setup_output fails synchronously; states were {states_a:?}"
    );
    assert_no_call_ended_contains(&call_states_a, "no output device", "alice");
    assert_call_slot_idle(
        &client_a,
        "dialer should leave the call slot idle after synchronous setup_output failure",
    );

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_output_synchronous_flag_disabled_still_connects() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new(
        "setup-output-happy-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "setup-output-happy-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");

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
    let client_b = build_client_with_accept_probe(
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
        accept_probe_b.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");
    accept_probe_b.wait_opened().await;
    client_b
        .telepathy
        .start_call(&contact_a)
        .await
        .expect("bob should accept the call");

    wait_for_connected(&call_states_a, "alice").await;
    wait_for_connected(&call_states_b, "bob").await;

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_output_setup_synchronous_failure_clears_state_and_releases_slot() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new(
        "room-output-setup-fail-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "room-output-setup-fail-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let call_states_a = Arc::new(Mutex::new(Vec::new()));

    let input_error_probe = StreamErrorProbe::new();
    let output_error_probe = StreamErrorProbe::new();
    let output_failure_host =
        CallbackCapturingAudioHost::new(input_error_probe, output_error_probe.clone());
    output_failure_host
        .fail_output_synchronously
        .store(true, Relaxed);
    let room_members = sorted_room_members(&contact_a, &contact_b);

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        output_failure_host,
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
        Default::default(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client a should start joining room");
    client_b
        .telepathy
        .join_room(room_members)
        .await
        .expect("client b should join room and send peer join");
    output_error_probe.wait_setup_attempted().await;

    wait_for_call_ended_contains(
        &call_states_a,
        "Audio device error",
        false,
        "room output setup failure",
    )
    .await;
    wait_for_slot_idle(&client_a, &contact_a.get_peer_id().to_string()).await;
    assert_eq!(
        client_a.telepathy.current_room_generation().await,
        None,
        "synchronous output setup failure after peer join must clear RoomState"
    );
    assert_call_slot_idle(
        &client_a,
        "synchronous room output setup failure must release the call slot",
    );

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_input_setup_synchronous_failure_clears_state_and_releases_slot() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new(
        "room-input-setup-fail-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "room-input-setup-fail-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let call_states_a = Arc::new(Mutex::new(Vec::new()));

    let input_error_probe = StreamErrorProbe::new();
    let output_error_probe = StreamErrorProbe::new();
    let input_failure_host =
        CallbackCapturingAudioHost::new(input_error_probe.clone(), output_error_probe);
    input_failure_host
        .fail_input_synchronously
        .store(true, Relaxed);

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        input_failure_host,
        call_states_a.clone(),
    )
    .await;

    client_a
        .telepathy
        .join_room(sorted_room_members(&contact_a, &contact_b))
        .await
        .expect("join_room should return after spawning its controller");
    input_error_probe.wait_setup_attempted().await;

    wait_for_call_ended_contains(
        &call_states_a,
        "Audio device error",
        false,
        "room input setup failure",
    )
    .await;
    wait_for_slot_idle(&client_a, &contact_a.get_peer_id().to_string()).await;
    assert_eq!(
        client_a.telepathy.current_room_generation().await,
        None,
        "synchronous input setup failure must clear RoomState"
    );
    assert_call_slot_idle(
        &client_a,
        "synchronous room input setup failure must release the call slot",
    );

    client_a.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_input_error_during_open_clears_state_releases_slot_and_skips_members() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new(
        "room-immediate-input-error-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "room-immediate-input-error-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_b = PendingAcceptProbe::default();

    let host = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new());
    host.fail_input_immediately.store(true, Relaxed);
    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        host,
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client_with_accept_probe(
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
        accept_probe_b.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .join_room(sorted_room_members(&contact_a, &contact_b))
        .await
        .expect("join_room should cancel a failed generation");

    wait_for_call_ended_contains(
        &call_states_a,
        "Microphone error",
        false,
        "immediate room input error",
    )
    .await;
    wait_for_slot_idle(&client_a, &contact_a.get_peer_id().to_string()).await;
    assert_eq!(
        client_a.telepathy.current_room_generation().await,
        None,
        "immediate input error must not leave a RoomState behind"
    );
    assert_call_slot_idle(
        &client_a,
        "immediate input error must release the RoomCall slot",
    );
    assert_eq!(
        accept_probe_b.opened.load(Relaxed),
        0,
        "failed room setup must not notify members"
    );
    assert!(
        call_state_snapshot(&call_states_a)
            .iter()
            .all(|state| !matches!(
                state,
                CallState::Waiting | CallState::Connected | CallState::RoomJoin(_)
            )),
        "failed room setup must not publish room member state"
    );

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
