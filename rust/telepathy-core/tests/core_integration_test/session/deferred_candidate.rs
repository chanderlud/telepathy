use crate::harness::{
    DEFAULT_SAMPLE_RATE, PendingAcceptProbe, SESSION_ALPN, TwoClientShutdownGuard,
    assert_no_busy_end, assert_no_call_ended_before_connected, bind_scripted_peer, build_client,
    build_client_with_accept_probe, call_state_snapshot, init_test_tracing, open_scripted_session,
    shared_relay_map, wait_for_connected, wait_for_initial_sessions, wait_for_log_line,
    wait_for_sessions,
};
use iroh::SecretKey;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};
use tokio::time::sleep;

#[tokio::test(flavor = "multi_thread")]
async fn buffered_candidate_hello_is_negotiated_after_predecessor_finishes() {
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
        "buffered-hello-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "buffered-hello-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_b = contact_b.get_peer_id();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_replacement_b = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_a = PendingAcceptProbe::default();

    let client_a = build_client_with_accept_probe(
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
        accept_probe_a.clone(),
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
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    wait_for_initial_sessions(&client_a, &contact_b, &old_client_b, &contact_a).await;
    let predecessor_id = client_a
        .telepathy
        .session_id(&peer_b)
        .await
        .expect("client_a should register the predecessor");
    let peer_b_id = peer_b.to_string();
    let predecessor_log_id = predecessor_id.to_string();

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
        call_states_replacement_b.clone(),
    )
    .await;
    replacement_client_b
        .telepathy
        .start_session(&contact_a)
        .await;
    replacement_client_b
        .session_status_probe
        .wait_for(
            contact_a.get_peer_id().as_bytes(),
            SessionStatus::Connected {
                relayed: false,
                remote_address: String::new(),
            },
        )
        .await;

    assert_eq!(
        client_a.telepathy.session_id(&peer_b).await,
        Some(predecessor_id),
        "the replacement must remain deferred behind its live predecessor"
    );

    replacement_client_b
        .telepathy
        .start_call(&contact_a)
        .await
        .expect("replacement should send its deferred Hello");
    assert_eq!(
        accept_probe_a.opened.load(Relaxed),
        0,
        "the deferred candidate must not negotiate its Hello before predecessor completion"
    );
    wait_for_log_line(
        &[
            "session_candidate_message_buffered",
            &peer_b_id,
            &predecessor_log_id,
        ],
        "replacement Hello must buffer behind the generated predecessor session",
    )
    .await;

    // Keep the endpoint alive to deliver stream closure. Shutting it down
    // here can leave A waiting for QUIC idle expiry past the Hello deadline.
    old_client_b.telepathy.stop_session(&contact_a).await;
    wait_for_log_line(
        &[
            "session_collision_candidate_promoted",
            &peer_b_id,
            &predecessor_log_id,
        ],
        "the completed predecessor must promote its buffered candidate",
    )
    .await;
    let promoted_id = client_a
        .telepathy
        .session_id(&peer_b)
        .await
        .expect("client_a should promote the deferred candidate");
    assert_ne!(
        promoted_id, predecessor_id,
        "only the completed predecessor may yield ownership to the candidate"
    );

    accept_probe_a.wait_opened().await;
    assert_eq!(
        accept_probe_a.opened.load(Relaxed),
        1,
        "the retained Hello should open exactly one prompt after promotion"
    );
    accept_probe_a.accept();
    accept_probe_a.wait_accepted().await;
    wait_for_connected(&call_states_a, "client_a buffered candidate Hello").await;
    wait_for_connected(
        &call_states_replacement_b,
        "replacement client_b buffered candidate Hello",
    )
    .await;

    let replacement_states = call_state_snapshot(&call_states_replacement_b);
    assert_no_busy_end(&replacement_states, "replacement client_b");
    assert_no_call_ended_before_connected(&replacement_states, "replacement client_b");

    replacement_client_b.telepathy.end_call().await;
    old_client_b.telepathy.shutdown().await;
    replacement_client_b.telepathy.shutdown().await;
    client_a.telepathy.shutdown().await;
}

/// The candidate waits behind the session that owns the call, and must still answer a
/// `Hello` itself.
#[tokio::test(flavor = "multi_thread")]
async fn call_on_deferred_same_identity_candidate_starves_without_reader() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    // Bob sorts before Alice so Alice's replacement dial becomes deferred on Bob.
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_b.public() < key_a.public() {
            break (key_a, key_b);
        }
    };
    let replacement_key_a = key_a.clone();
    let contact_a = Contact::new(
        "deferred-candidate-caller-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "deferred-candidate-callee-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let call_states_replacement_a = Arc::new(Mutex::new(Vec::new()));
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
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    let predecessor_id = client_b
        .telepathy
        .session_id(&peer_a)
        .await
        .expect("bob should register Alice's listener predecessor session");

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the call");
    accept_probe_b.wait_opened().await;
    accept_probe_b.accept();
    wait_for_connected(&call_states_a, "alice original call").await;
    wait_for_connected(&call_states_b, "bob original call").await;
    let active_predecessor_slot = client_b.telepathy.call_slot().snapshot();
    assert_eq!(active_predecessor_slot.state, CallSlotState::ActiveDirect);
    assert_eq!(active_predecessor_slot.direct_peer, Some(peer_a));

    let replacement_client_a = build_client(
        relay_map,
        replacement_key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_replacement_a.clone(),
    )
    .await;
    replacement_client_a
        .telepathy
        .start_session(&contact_b)
        .await;
    replacement_client_a
        .session_status_probe
        .wait_for(
            peer_b.as_bytes(),
            SessionStatus::Connected {
                relayed: false,
                remote_address: String::new(),
            },
        )
        .await;
    let replacement_predecessor_id = client_b.telepathy.session_id(&peer_a).await;
    let replacement_slot = client_b.telepathy.call_slot().snapshot();
    assert_eq!(
        replacement_predecessor_id,
        Some(predecessor_id),
        "bob must retain the predecessor while Alice's replacement is deferred"
    );
    assert_eq!(
        replacement_slot, active_predecessor_slot,
        "deferred candidate setup must preserve Bob's active predecessor slot before its call"
    );

    let started = std::time::Instant::now();
    replacement_client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("replacement should start its call");
    let terminal = async {
        loop {
            let states = call_state_snapshot(&call_states_replacement_a);
            if states
                .iter()
                .any(|state| matches!(state, CallState::CallEnded(_, _)))
            {
                return states;
            }
            sleep(Duration::from_millis(50)).await;
        }
    };
    let states = tokio::time::timeout(Duration::from_secs(12), terminal)
        .await
        .unwrap_or_else(|_| panic!("replacement call should terminalize"));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "a call on a deferred candidate must be answered promptly (Busy), not starve for the full HelloAck timeout; states={states:?}"
    );
    assert!(
        states.iter().any(|state| matches!(
            state,
            CallState::CallEnded(message, _) if message.contains("busy")
        )),
        "the deferred candidate should answer Busy while the predecessor owns an active call; states={states:?}"
    );

    assert!(
        !call_state_snapshot(&call_states_b)
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(_, _))),
        "bob's active call must survive the deferred candidate"
    );

    client_a.telepathy.end_call().await;
    replacement_client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
    client_a.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_cancels_deferred_listener_candidate_before_stream_bootstrap() {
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
        "deferred-listener-shutdown-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "deferred-listener-shutdown-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();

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
    let endpoint_b = bind_scripted_peer(relay_map, key_b).await;
    let _session = open_scripted_session(&endpoint_b, peer_a).await;
    client_a
        .session_status_probe
        .wait_for(
            peer_b.as_bytes(),
            SessionStatus::Connected {
                relayed: false,
                remote_address: String::new(),
            },
        )
        .await;

    // Bob connects again and never opens the stream the deferred listener waits for.
    let _silent = endpoint_b.connect(peer_a, SESSION_ALPN).await.unwrap();
    wait_for_log_line(
        &[
            "session_collision_deferred_candidate",
            &peer_b.to_string(),
            "connection.side.client=false",
        ],
        "target must register its deferred listener candidate before remote stream bootstrap",
    )
    .await;

    let target_shutdown =
        tokio::time::timeout(Duration::from_secs(5), client_a.telepathy.shutdown()).await;

    endpoint_b.close().await;

    assert!(
        target_shutdown.is_ok(),
        "target shutdown must cancel its deferred listener candidate before stream bootstrap"
    );
    assert_eq!(client_a.telepathy.session_id(&peer_b).await, None);
    assert_eq!(
        client_a.telepathy.call_slot().snapshot().state,
        CallSlotState::Idle,
        "shutdown must not create an active direct-call state"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn deferred_client_candidate_bootstraps_remote_stream_accept() {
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
        "deferred-client-candidate-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "deferred-client-candidate-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();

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

    client_b.session_status_probe.park_connecting();
    client_b.telepathy.start_session(&contact_a).await;
    client_b
        .session_status_probe
        .wait_for(peer_a.as_bytes(), SessionStatus::Connecting)
        .await;

    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_b.session_status_probe.release_connecting();
    wait_for_log_line(
        &["session_candidate_keepalive_received", &peer_b.to_string()],
        "deferred client candidate must make its stream visible to the remote acceptor",
    )
    .await;

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
