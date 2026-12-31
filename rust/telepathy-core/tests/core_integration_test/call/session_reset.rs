use crate::harness;
use crate::harness::{
    CallbackSpec, DEFAULT_SAMPLE_RATE, ManagerLifecycle, PendingAcceptProbe,
    TwoClientShutdownGuard, assert_call_slot_idle, build_client, build_client_with,
    build_client_with_accept_probe, call_state_snapshot, init_test_tracing, shared_relay_map,
    wait_for_active_transport, wait_for_connected, wait_for_log_line, wait_for_sessions,
    wait_for_slot_idle,
};
use iroh::SecretKey;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact};
use tokio::time::sleep;

#[tokio::test(flavor = "multi_thread")]
async fn reset_sessions_clears_pending_outgoing_slot() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_id_b = contact_b.get_peer_id();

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
        call_states_a,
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
        call_states_b,
        accept_probe_b.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    harness::wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");

    // The remote prompt proves the outgoing offer was sent. Keep it unanswered so
    // shutdown drains a pending call, regardless of how quickly it reaches Bob.
    accept_probe_b.wait_opened().await;
    let before = client_a.telepathy.call_slot().snapshot();
    assert_eq!(
        before.state,
        CallSlotState::PendingOutgoing,
        "slot should be PendingOutgoing after start_call; got {before:?}"
    );
    assert_eq!(before.direct_peer, Some(peer_id_b));

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;

    let after = client_a.telepathy.call_slot().snapshot();
    assert_eq!(
        after.state,
        CallSlotState::Idle,
        "call slot must be Idle after reset_sessions clears the pending slot; got {after:?}"
    );
    assert_eq!(
        after.direct_peer, None,
        "no peer should own the slot after reset_sessions; got {after:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn reset_sessions_clears_pending_incoming_slot() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_id_a = contact_a.get_peer_id();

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
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");
    accept_probe_b.wait_opened().await;

    let before = client_b.telepathy.call_slot().snapshot();
    assert_eq!(
        before.state,
        CallSlotState::PendingIncoming,
        "slot should be PendingIncoming after the Hello arrived; got {before:?}"
    );
    assert_eq!(before.direct_peer, Some(peer_id_a));

    let shutdown_b = client_b.telepathy.shutdown();
    tokio::pin!(shutdown_b);
    tokio::join!(
        async {
            shutdown_b.await;
        },
        async {
            accept_probe_b.wait_cancelled().await;
            assert_call_slot_idle(
                &client_b,
                "reset cancellation must not be visible while its pending slot is held",
            );
        }
    );
    client_a.telepathy.shutdown().await;

    wait_for_slot_idle(&client_b, &peer_id_a.to_string()).await;

    let after = client_b.telepathy.call_slot().snapshot();
    assert_eq!(
        after.state,
        CallSlotState::Idle,
        "call slot must be Idle after reset_sessions clears the pending incoming slot; got {after:?}"
    );
    assert_eq!(
        after.direct_peer, None,
        "no peer should own the slot after reset_sessions; got {after:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn accept_prompt_cancellation_is_visible_only_after_pending_slot_release() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new(
        "cancellation-order-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "cancellation-order-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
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
        Arc::new(Mutex::new(Vec::new())),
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
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("caller should start the pending call");
    accept_probe_b.wait_opened().await;

    client_a.telepathy.end_call().await;
    accept_probe_b.wait_cancelled().await;

    assert_call_slot_idle(
        &client_b,
        "accept cancellation must not be observable while its pending slot is held",
    );
    client_b
        .telepathy
        .join_room(vec![])
        .await
        .expect("callee should immediately join a room after observing prompt cancellation");

    client_b.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_shutdown_during_pending_acceptance_ends_call_and_clears_caller_state() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("Alice Caller".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("Bob Callee".to_string(), key_b.public().to_string())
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
        call_states_b,
        accept_probe_b.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    wait_for_active_transport(&client_a, "caller before remote shutdown").await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("caller should start the outgoing call");
    accept_probe_b.wait_opened().await;
    let caller_pending = client_a.telepathy.call_slot().snapshot();
    assert_eq!(caller_pending.state, CallSlotState::PendingOutgoing);
    assert_eq!(caller_pending.direct_peer, Some(peer_b));
    let callee_pending = client_b.telepathy.call_slot().snapshot();
    assert_eq!(callee_pending.state, CallSlotState::PendingIncoming);
    assert_eq!(callee_pending.direct_peer, Some(peer_a));

    client_b.telepathy.shutdown().await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let caller_states = call_state_snapshot(&call_states_a);
        let terminal_observed = caller_states
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(_, true)));
        let slot_idle = client_a.telepathy.call_slot().current() == CallSlotState::Idle;
        let session_inactive = !client_a.is_active.load(Relaxed)
            && !client_a.telepathy.session(&peer_b).await.is_some();
        if terminal_observed && slot_idle && session_inactive
            || tokio::time::Instant::now() >= deadline
        {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }

    let caller_states = call_state_snapshot(&call_states_a);
    let caller_slot = client_a.telepathy.call_slot().snapshot();
    let caller_session_present = client_a.telepathy.session(&peer_b).await.is_some();
    let caller_session_active = client_a.is_active.load(Relaxed);
    client_a.telepathy.shutdown().await;

    let expected_message = "Bob Callee did not accept the call because the session was stopped";
    let matching_terminal_count = caller_states
        .iter()
        .filter(|state| {
            matches!(state, CallState::CallEnded(message, true) if message == expected_message)
        })
        .count();
    assert_eq!(
        matching_terminal_count, 1,
        "remote graceful shutdown must emit exactly one session-stopped CallEnded; \
         states={caller_states:?}, slot={caller_slot:?}, \
         session_present={caller_session_present}, session_active={caller_session_active}"
    );
    assert_eq!(caller_slot.state, CallSlotState::Idle);
    assert_eq!(caller_slot.direct_peer, None);
    assert!(!caller_session_present);
    assert!(!caller_session_active);
}

#[tokio::test(flavor = "multi_thread")]
async fn reset_sessions_cancels_public_pending_outgoing_acceptance() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("client-b".to_string(), key_b.public().to_string())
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
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");
    accept_probe_b.wait_opened().await;

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
    accept_probe_b.wait_cancelled().await;

    let after = client_a.telepathy.call_slot().snapshot();
    assert_eq!(
        after.state,
        CallSlotState::Idle,
        "call slot must be Idle after reset_sessions clears the public outgoing call; got {after:?}"
    );
    assert_eq!(
        after.direct_peer, None,
        "no peer should own the slot after reset_sessions; got {after:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_manager_recovers_slot_respawns_sessions_and_allows_fresh_start_call() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_id_a = contact_a.get_peer_id();
    let peer_id_b = contact_b.get_peer_id();

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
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
        call_states_a.clone(),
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
        call_states_b.clone(),
        accept_probe_b.clone(),
    )
    .await;

    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    client_a.telepathy.start_session(&contact_b).await;
    harness::wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    let pre_restart_session_a = client_a.telepathy.session_id(&peer_id_b).await.unwrap();
    let pre_restart_session_b = client_b.telepathy.session_id(&peer_id_a).await.unwrap();

    // Hold the first call at Bob's prompt. Wait for its withdrawal on both sides
    // so Bob has no accepted call to hold when Alice's transport closes.
    let first_call = client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("Alice should start the outgoing call")
        .expect("the start was not cancelled");
    accept_probe_b.wait_opened().await;
    client_a.telepathy.end_call().await;
    accept_probe_b.wait_cancelled().await;
    wait_for_slot_idle(&client_a, "Alice before restart").await;
    wait_for_slot_idle(&client_b, "Bob before restart").await;

    tokio::time::timeout(
        Duration::from_secs(15),
        client_a.telepathy.restart_manager(),
    )
    .await
    .expect("restart_manager should not hang waiting for the new manager to come online")
    .expect("restart_manager should succeed while the slot is idle");

    let after_restart = client_a.telepathy.call_slot().snapshot();
    assert_eq!(
        after_restart.state,
        CallSlotState::Idle,
        "call slot must be Idle after restart_manager; got {after_restart:?}"
    );
    assert_eq!(
        after_restart.direct_peer, None,
        "no peer should own the slot after restart_manager; got {after_restart:?}"
    );

    // Bob can still be tearing down the old session. The new call can wait for
    // Alice's session attempt, which restart_manager schedules before returning.
    wait_for_log_line(
        &["session_cleaned_up", &pre_restart_session_b.to_string()],
        "Bob's pre-restart session should finish",
    )
    .await;
    let fresh_call = tokio::time::timeout(
        Duration::from_secs(15),
        client_a.telepathy.start_call(&contact_b),
    )
    .await
    .expect("Alice's new session attempt should finish")
    .expect("start_call after restart_manager should succeed")
    .expect("the start was not cancelled");
    assert!(fresh_call > first_call);

    accept_probe_b.wait_opened_count(2).await;
    accept_probe_b.accept();
    tokio::join!(
        wait_for_connected(&call_states_a, "Alice's fresh call"),
        wait_for_connected(&call_states_b, "Bob's fresh call"),
    );
    let fresh_owner = client_a.telepathy.call_slot().snapshot();
    assert_eq!(fresh_owner.state, CallSlotState::ActiveDirect);
    assert_eq!(fresh_owner.direct_peer, Some(peer_id_b));
    assert_eq!(fresh_owner.generation, fresh_call);
    assert_ne!(
        client_a.telepathy.session_id(&peer_id_b).await.unwrap(),
        pre_restart_session_a
    );
    assert_ne!(
        client_b.telepathy.session_id(&peer_id_a).await.unwrap(),
        pre_restart_session_b
    );

    client_a.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, "Alice after restart").await;
    wait_for_slot_idle(&client_b, "Bob after restart").await;

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
