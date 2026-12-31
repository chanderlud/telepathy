use crate::harness::{
    CallbackSpec, DEFAULT_SAMPLE_RATE, PendingAcceptProbe, TwoClientShutdownGuard, build_client,
    build_client_with, call_state_snapshot, init_test_tracing, shared_relay_map,
    wait_for_initial_sessions, wait_for_log_line, wait_for_slot_idle, wait_for_stable_session_pair,
};
use iroh::SecretKey;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CallState, CodecConfig, Contact};
use tokio::time::sleep;

#[tokio::test(flavor = "multi_thread")]
async fn stale_session_with_fresh_replacement_does_not_send_busy() {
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
    let replacement_key = key_a.clone();
    let contact_a = Contact::new("Amélie Durand".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("Björk Jónsdóttir".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();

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

    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    client_a.telepathy.start_session(&contact_b).await;
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    let stale_id = client_b.telepathy.session_id(&peer_a).await.unwrap();

    // Room handoff keeps the displaced transport alive until the winner joins.
    // The room occupies B's slot, so bypassing session validation would send Busy.
    client_b
        .telepathy
        .join_room(vec![peer_a.to_string(), peer_b.to_string()])
        .await
        .expect("callee should join a room containing the caller");
    let replacement_a = build_client(
        relay_map,
        replacement_key,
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
    replacement_a.telepathy.start_session(&contact_b).await;
    wait_for_stable_session_pair(&client_b, &peer_a, &replacement_a, &peer_b, Some(stale_id)).await;
    let fresh_id = client_b.telepathy.session_id(&peer_a).await.unwrap();

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("the original caller should send Hello on its live transport");
    wait_for_log_line(
        &["incoming_call_skipped_stale_session", &stale_id.to_string()],
        "the displaced callee must validate the original caller's direct Hello",
    )
    .await;

    // Allow an incorrect Busy reply to make the round trip on the original transport.
    let busy = format!("{} is busy", contact_b.nickname());
    sleep(Duration::from_millis(500)).await;
    let states = call_state_snapshot(&call_states_a);
    assert!(
        !states
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(reason, true) if reason == &busy)),
        "the displaced session must never answer Busy; states={states:?}"
    );
    assert_eq!(client_b.telepathy.session_id(&peer_a).await, Some(fresh_id));

    shutdown_guard.disarm();
    client_a.telepathy.shutdown().await;
    replacement_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_session_with_no_replacement_closes_connection_promptly() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("Amélie Durand".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("Björk Jónsdóttir".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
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
    let caller_session = client_a.telepathy.session_id(&peer_b).await.unwrap();
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("caller should start the outgoing call");
    accept_probe_b.wait_opened().await;

    tokio::time::timeout(Duration::from_secs(5), async {
        client_b.telepathy.stop_session(&contact_a).await;
        accept_probe_b.wait_cancelled().await;
        wait_for_log_line(
            &["session_cleaned_up", &caller_session.to_string()],
            "the caller's transport must close before the Hello timeout",
        )
        .await;
        wait_for_slot_idle(&client_a, &peer_b.to_string()).await;
    })
    .await
    .expect("stopping the callee session should promptly close the pending call's transport");

    assert_eq!(client_b.telepathy.session_id(&peer_a).await, None);
    assert_eq!(client_a.telepathy.session_id(&peer_b).await, None);
    let states = call_state_snapshot(&call_states_a);
    let busy = format!("{} is busy", contact_b.nickname());
    let no_response = format!("{} did not respond to the call", contact_b.nickname());
    assert!(
        !states.iter().any(|state| matches!(
            state,
            CallState::CallEnded(reason, true) if reason == &busy || reason == &no_response
        )),
        "the pending offer should end through transport loss; states={states:?}"
    );

    shutdown_guard.disarm();
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
