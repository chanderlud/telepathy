use crate::harness::{
    CallbackSpec, DEFAULT_SAMPLE_RATE, ManagerLifecycle, PendingAcceptProbe,
    TwoClientShutdownGuard, build_client, build_client_with, build_client_with_accept_probe,
    init_test_tracing, shared_relay_map, wait_for_active_transport, wait_for_connected,
    wait_for_initial_sessions, wait_for_sessions, wait_for_stable_session_pair,
};
use iroh::SecretKey;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CodecConfig, Contact, SessionStatus};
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
