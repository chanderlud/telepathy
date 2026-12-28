use crate::common::{
    CallbackSpec, DEFAULT_SAMPLE_RATE, ManagerLifecycle, PendingAcceptProbe,
    TwoClientShutdownGuard, assert_no_busy_end, assert_no_call_ended_before_connected,
    build_client, build_client_with, build_client_with_accept_probe, call_state_snapshot,
    init_test_tracing, shared_address_lookup, shared_relay_map, wait_for_active_transport,
    wait_for_connected, wait_for_initial_sessions, wait_for_log_line, wait_for_sessions,
    wait_for_slot_idle, wait_for_stable_session_pair,
};

use crate::scripted_peer::{SESSION_ALPN, bind_scripted_peer, open_scripted_session};
use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::types::Contact;
use telepathy_core::types::{CallState, CodecConfig, SessionStatus};
use tokio::time::sleep;

#[tokio::test(flavor = "multi_thread")]
async fn session_collision_doesnt_fail() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("client-b".to_string(), key_b.public().to_string())
        .expect("contact a invalid");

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

    tokio::join!(
        client_a.telepathy.start_session(&contact_b),
        client_b.telepathy.start_session(&contact_a),
    );

    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("client_a should start a call after simultaneous session dialing");
    wait_for_connected(&call_states_a, "simultaneous-dial client_a").await;
    wait_for_connected(&call_states_b, "simultaneous-dial client_b").await;
    client_a.telepathy.end_call().await;

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_predecessor_promotes_same_identity_replacement_and_allows_call() {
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
        "replacement-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "replacement-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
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
    wait_for_active_transport(&client_a, "client_a predecessor").await;
    wait_for_active_transport(&old_client_b, "old client_b").await;

    let predecessor_id = client_a
        .telepathy
        .session_id(&peer_b)
        .await
        .expect("client_a should register the predecessor");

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
        "the retained candidate must wait while the predecessor remains live"
    );

    old_client_b.telepathy.shutdown().await;

    // Poll the session map directly: the connection-level Connected status can
    // precede the retained candidate's promotion, so it cannot gate this assert.
    let promoted_id = {
        let promoted = async {
            loop {
                let current = client_a.telepathy.session_id(&peer_b).await;
                if current != Some(predecessor_id) {
                    return current.expect("client_a should promote the retained candidate");
                }
                sleep(Duration::from_millis(25)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(60), promoted)
            .await
            .unwrap_or_else(|_| {
                panic!("the completed predecessor must be replaced by the fresh candidate")
            })
    };
    assert_ne!(
        promoted_id, predecessor_id,
        "the completed predecessor must be replaced by the fresh candidate"
    );

    replacement_client_b
        .telepathy
        .start_call(&contact_a)
        .await
        .expect("the promoted session should carry a new call");
    wait_for_connected(&call_states_replacement_b, "replacement client_b").await;
    wait_for_connected(&call_states_a, "client_a after handoff").await;

    replacement_client_b.telepathy.end_call().await;
    replacement_client_b.telepathy.shutdown().await;
    client_a.telepathy.shutdown().await;
}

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

#[tokio::test(flavor = "multi_thread")]
async fn prompt_cancellation_then_manager_restart_promotes_replacement_and_connects() {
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
    let contact_a = Contact::new(
        "restart-prompt-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "restart-prompt-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let accept_probe_b = PendingAcceptProbe::default();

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
        CallbackSpec {
            lifecycle: ManagerLifecycle::Restartable,
            ..Default::default()
        },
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
        .start_call(&contact_b)
        .await
        .expect("alice should open Bob's pending prompt");
    accept_probe_b.wait_opened().await;
    client_a.telepathy.end_call().await;
    accept_probe_b.wait_cancelled().await;

    let predecessor_id = client_b
        .telepathy
        .session_id(&peer_a)
        .await
        .expect("bob should retain Alice's predecessor before restart");
    let connected_before_restart = client_a
        .session_status_probe
        .connected_count(peer_b.as_bytes());

    let mut predecessor_current_at_redial = false;
    let reconnect = async {
        client_a.session_status_probe.park_connecting();
        let (restart_result, ()) = tokio::join!(client_a.telepathy.restart_manager(), async {
            client_a
                .session_status_probe
                .wait_for(peer_b.as_bytes(), SessionStatus::Connecting)
                .await;
            // Bob usually still owns the predecessor here (#92), but he can notice the closed
            // connection before the replacement dial is parked. It must connect either way.
            predecessor_current_at_redial = client_b
                .telepathy
                .session_id(&peer_a)
                .await
                .is_some_and(|id| id == predecessor_id);
            client_a.session_status_probe.release_connecting();
        });
        restart_result.expect("Alice's restart should succeed after prompt cancellation");
        wait_for_stable_session_pair(&client_b, &peer_a, &client_a, &peer_b, Some(predecessor_id))
            .await;
    };
    let reconnect_result = tokio::time::timeout(Duration::from_secs(15), reconnect).await;
    let connected_after_restart = client_a
        .session_status_probe
        .wait_for_connected_count(
            peer_b.as_bytes(),
            connected_before_restart + 1,
            Duration::from_secs(5),
        )
        .await;

    shutdown_guard.disarm();
    drop(shutdown_guard);
    tokio::time::timeout(Duration::from_secs(15), client_a.telepathy.shutdown())
        .await
        .expect("Alice shutdown should complete after restart reproduction");
    tokio::time::timeout(Duration::from_secs(15), client_b.telepathy.shutdown())
        .await
        .expect("Bob shutdown should complete after restart reproduction");

    assert_eq!(
        connected_after_restart,
        connected_before_restart + 1,
        "Alice's replacement must reach exactly one new Connected status after restart; reconnect_result={reconnect_result:?}, predecessor_current_at_redial={predecessor_current_at_redial}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn memory_address_lookup_resolves_peer_over_relay() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let lookup = shared_address_lookup();

    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("lookup-client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("lookup-client-b".to_string(), key_b.public().to_string())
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

    assert!(
        lookup.get_endpoint_info(contact_a.get_peer_id()).is_some(),
        "shared MemoryLookup must contain an entry for client-a after bind"
    );
    assert!(
        lookup.get_endpoint_info(contact_b.get_peer_id()).is_some(),
        "shared MemoryLookup must contain an entry for client-b after bind"
    );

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
        .expect("bob should match the pending incoming call");

    wait_for_connected(&call_states_a, "alice").await;
    wait_for_connected(&call_states_b, "bob").await;
    accept_probe_b.wait_cancelled().await;

    let states_a = call_state_snapshot(&call_states_a);
    let states_b = call_state_snapshot(&call_states_b);
    assert_no_busy_end(&states_a, "alice");
    assert_no_busy_end(&states_b, "bob");
    assert_no_call_ended_before_connected(&states_a, "alice");
    assert_no_call_ended_before_connected(&states_b, "bob");

    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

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

/// Bob's dial is parked before it connects, so Alice's `Hello` opens his prompt on her
/// session, and his dial then replaces that session under the pending prompt.
#[tokio::test(flavor = "multi_thread")]
async fn session_collision_kept_new_preserves_pending_accept_prompt() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    // Bob sorts first, so his outbound connection wins the collision on his side.
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_b.public() < key_a.public() {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new(
        "prompt-collision-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "prompt-collision-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();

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

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");
    accept_probe_b.wait_opened().await;
    assert_eq!(
        accept_probe_b.opened.load(Relaxed),
        1,
        "bob should have exactly one pending accept prompt before the collision"
    );

    client_b.session_status_probe.release_connecting();
    wait_for_stable_session_pair(&client_b, &peer_a, &client_a, &peer_b, None).await;

    // Leave time for a wrongful cancellation to surface.
    sleep(Duration::from_secs(1)).await;
    assert_eq!(
        accept_probe_b.cancelled.load(Relaxed),
        0,
        "session collision must not cancel the pending accept prompt; \
         cancelling it drops the in-flight call offer — the system-test \
         failure mode where accept_call is rejected with \
         'unknown accept_call request_id'"
    );

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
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

/// The contact's device refuses every connection. The dial tries five times and is given
/// up, so the contact is shown offline and not dialed for ever.
#[tokio::test(flavor = "multi_thread")]
async fn a_dial_that_is_refused_every_time_is_given_up_after_five_attempts() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let refusing = bind_scripted_peer(relay_map, SecretKey::generate()).await;
    refusing.online().await;
    shared_address_lookup().add_endpoint_info(refusing.addr());
    let refusing_id = refusing.id();
    let contact = Contact::new("Fernanda Araújo".into(), refusing_id.to_string()).unwrap();
    let refuser = {
        let refusing = refusing.clone();
        tokio::spawn(async move {
            while let Some(incoming) = refusing.accept().await {
                incoming.refuse();
            }
        })
    };
    let client = build_client(
        relay_map,
        SecretKey::generate(),
        vec![contact.clone()],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Default::default(),
    )
    .await;

    client.telepathy.try_start_session(&contact).await.unwrap();
    tokio::time::timeout(
        Duration::from_secs(30),
        client
            .session_status_probe
            .wait_for(refusing_id.as_bytes(), SessionStatus::Inactive),
    )
    .await
    .expect("the dial is given up");
    let peer = refusing_id.to_string();
    let logged = |event| crate::common::log_lines_containing(&[event, &peer]).len();
    let (failed_with_another_to_follow, given_up) =
        (logged("connect_failed"), logged("connect_abandoned"));
    client.telepathy.shutdown().await;
    refusing.close().await;
    refuser.abort();

    assert_eq!((failed_with_another_to_follow, given_up), (4, 1));
}

/// The contact's device has no direct path, so its session runs through a relay. The
/// frontend shows that, with the relay's name where a direct session has an address.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_through_a_relay_is_shown_as_relayed_under_the_relays_name() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let key = SecretKey::generate();
    let client_id = key.public();
    let relay_only_key = SecretKey::generate();
    let relay_only_id = relay_only_key.public();
    let contact = Contact::new("Nilufar Rashidova".into(), relay_only_id.to_string()).unwrap();
    let client = build_client(
        relay_map,
        key,
        vec![contact],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Default::default(),
    )
    .await;
    let relay_only = Endpoint::builder(presets::Empty)
        .secret_key(relay_only_key)
        .crypto_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .alpns(vec![SESSION_ALPN.to_vec()])
        .relay_mode(RelayMode::Custom(relay_map.clone()))
        .ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify())
        .clear_ip_transports()
        .bind()
        .await
        .unwrap();
    relay_only.online().await;
    let relay = relay_only.addr().relay_urls().next().unwrap().clone();
    let through_relay = EndpointAddr::new(client_id).with_relay_url(relay.clone());

    let _session = open_scripted_session(&relay_only, through_relay).await;
    let connected = SessionStatus::Connected {
        relayed: false,
        remote_address: String::new(),
    };
    client
        .session_status_probe
        .wait_for(relay_only_id.as_bytes(), connected)
        .await;
    let shown = client.session_status_probe.status(relay_only_id.as_bytes());
    client.telepathy.shutdown().await;
    relay_only.close().await;

    let relay_name = format!("{}:{}", relay.host_str().unwrap(), relay.port().unwrap());
    assert!(
        matches!(
            &shown,
            Some(SessionStatus::Connected { relayed: true, remote_address }) if *remote_address == relay_name
        ),
        "{shown:?} for a session through {relay_name}"
    );
}

/// The frontend shows a contact as connecting from its request on, so it needs an answer
/// also when the contact is connected already.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_for_a_connected_contact_reports_its_session_again() {
    init_test_tracing();
    let (key_a, key_b) = (SecretKey::generate(), SecretKey::generate());
    let contact_a = Contact::new("Aoife Byrne".into(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Władysław".into(), key_b.public().to_string()).unwrap();
    let client = async |key, contact: &Contact| {
        let host = MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        );
        let codec_config = CodecConfig::new(true, true, 5.0);
        let contacts = vec![contact.clone()];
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
    let client_a = client(key_a, &contact_b).await;
    let client_b = client(key_b, &contact_a).await;
    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    let peer_b = contact_b.get_peer_id();
    let statuses = &client_a.session_status_probe;
    let reports =
        |count, within| statuses.wait_for_connected_count(peer_b.as_bytes(), count, within);
    // The path can still change shortly after the start, which is reported too.
    let mut settled = reports(1, Duration::from_secs(5)).await;
    while reports(settled + 1, Duration::from_millis(2_500)).await > settled {
        settled += 1;
    }
    let session = client_a.telepathy.session_id(&peer_b).await;
    let dials = statuses.connecting_count(peer_b.as_bytes());

    client_a.telepathy.start_session(&contact_b).await;

    let answered = reports(settled + 1, Duration::from_secs(5)).await;
    assert_eq!(answered, settled + 1, "the request is not answered");
    assert_eq!(client_a.telepathy.session_id(&peer_b).await, session);
    assert_eq!(statuses.connecting_count(peer_b.as_bytes()), dials);
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
