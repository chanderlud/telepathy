use crate::harness::{
    DEFAULT_SAMPLE_RATE, PendingAcceptProbe, assert_call_slot_idle, build_client,
    build_client_with_accept_probe, init_test_tracing, shared_relay_map, wait_for_connected,
    wait_for_log_line, wait_for_sessions, wait_for_stable_session_pair,
};
use iroh::SecretKey;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CodecConfig, Contact};

#[tokio::test(flavor = "multi_thread")]
async fn stale_collision_loser_cleanup_preserves_replacement_pending_outgoing() {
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
    let replacement_key_b = key_b.clone();
    let contact_a = Contact::new(
        "collision-cleanup-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "collision-cleanup-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_replacement_b = Arc::new(Mutex::new(Vec::new()));
    let predecessor_accept_probe = PendingAcceptProbe::default();
    let replacement_accept_probe = PendingAcceptProbe::default();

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
    let predecessor_client_b = build_client_with_accept_probe(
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
        predecessor_accept_probe.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    predecessor_client_b
        .telepathy
        .start_session(&contact_a)
        .await;
    wait_for_sessions(&client_a, &contact_b, &predecessor_client_b, &contact_a).await;

    let predecessor_id = client_a
        .telepathy
        .session_id(&peer_b)
        .await
        .expect("client a should register the predecessor session");

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("client a should start the pending outgoing call");
    predecessor_accept_probe.wait_opened().await;
    let pending_owner = client_a.telepathy.call_slot().snapshot();
    assert_eq!(pending_owner.state, CallSlotState::PendingOutgoing);
    assert_eq!(pending_owner.direct_peer, Some(peer_b));

    let replacement_client_b = build_client_with_accept_probe(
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
        replacement_accept_probe.clone(),
    )
    .await;
    replacement_client_b
        .telepathy
        .start_session(&contact_a)
        .await;
    wait_for_log_line(
        &[
            "session_collision_kept_new",
            &peer_b.to_string(),
            &predecessor_id.to_string(),
        ],
        "the incoming winner must be installed before closing the predecessor",
    )
    .await;

    predecessor_client_b.telepathy.shutdown().await;
    wait_for_log_line(
        &["session_cleaned_up", &predecessor_id.to_string()],
        "the original session must finish its cleanup before checking the slot",
    )
    .await;

    wait_for_stable_session_pair(
        &client_a,
        &peer_b,
        &replacement_client_b,
        &peer_a,
        Some(predecessor_id),
    )
    .await;
    let replacement_owner = client_a.telepathy.call_slot().snapshot();
    if replacement_owner != pending_owner {
        replacement_client_b.telepathy.shutdown().await;
        client_a.telepathy.shutdown().await;
    }
    assert_eq!(
        replacement_owner, pending_owner,
        "stale collision-loser cleanup must preserve the replacement session's exact pending call ownership"
    );

    replacement_accept_probe.wait_opened().await;
    replacement_client_b
        .telepathy
        .start_call(&contact_a)
        .await
        .expect("replacement should match the retained pending call");
    wait_for_connected(&call_states_a, "client a replacement call").await;
    wait_for_connected(
        &call_states_replacement_b,
        "replacement client b matched call",
    )
    .await;

    let connected_owner = client_a.telepathy.call_slot().snapshot();
    assert_eq!(connected_owner.state, CallSlotState::ActiveDirect);
    assert_eq!(connected_owner.direct_peer, pending_owner.direct_peer);
    assert_eq!(connected_owner.generation, pending_owner.generation);

    client_a.telepathy.end_call().await;
    replacement_client_b.telepathy.shutdown().await;
    client_a.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_incoming_owner_cannot_release_replacement_matched_generation() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_b.public() > key_a.public() {
            break (key_a, key_b);
        }
    };
    let replacement_key_a = key_a.clone();
    let contact_a = Contact::new(
        "incoming-collision-caller-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "incoming-collision-callee-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let accept_probe_b = PendingAcceptProbe::default();
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let call_states_replacement_a = Arc::new(Mutex::new(Vec::new()));
    let predecessor_client_a = build_client(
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
        call_states_b.clone(),
        accept_probe_b.clone(),
    )
    .await;

    predecessor_client_a
        .telepathy
        .start_session(&contact_b)
        .await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&predecessor_client_a, &contact_b, &client_b, &contact_a).await;
    let predecessor_id = client_b
        .telepathy
        .session_id(&peer_a)
        .await
        .expect("callee should register predecessor session");

    predecessor_client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("predecessor should start incoming call");
    accept_probe_b.wait_opened().await;
    let pending_owner = client_b.telepathy.call_slot().snapshot();
    assert_eq!(pending_owner.state, CallSlotState::PendingIncoming);
    assert_eq!(pending_owner.direct_peer, Some(peer_a));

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
    wait_for_stable_session_pair(
        &client_b,
        &peer_a,
        &replacement_client_a,
        &peer_b,
        Some(predecessor_id),
    )
    .await;
    predecessor_client_a.telepathy.shutdown().await;

    let after_predecessor = client_b.telepathy.call_slot().snapshot();
    if after_predecessor != pending_owner {
        replacement_client_a.telepathy.shutdown().await;
        client_b.telepathy.shutdown().await;
    }
    assert_eq!(
        after_predecessor, pending_owner,
        "stale incoming owner must not release generation retained by replacement session"
    );
    assert_eq!(
        accept_probe_b.cancelled.load(Relaxed),
        0,
        "the offer may still arrive on the replacement, so its prompt stays open"
    );

    replacement_client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("replacement should call with an offer of its own");
    accept_probe_b.wait_opened_count(2).await;
    accept_probe_b.wait_cancelled().await;
    let replacement_owner = client_b.telepathy.call_slot().snapshot();
    assert_eq!(replacement_owner.state, CallSlotState::PendingIncoming);
    assert_eq!(replacement_owner.direct_peer, Some(peer_a));
    assert_ne!(
        replacement_owner.generation, pending_owner.generation,
        "another offer is another call, which the first prompt cannot answer"
    );

    replacement_client_a.telepathy.end_call().await;
    accept_probe_b.wait_cancelled_count(2).await;
    assert_call_slot_idle(
        &client_b,
        "replacement cancellation must release transferred incoming ownership",
    );

    replacement_client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("replacement should start a fresh call after cancellation");
    accept_probe_b.wait_opened_count(3).await;

    client_b
        .telepathy
        .start_call(&contact_a)
        .await
        .expect("callee should accept replacement call");
    wait_for_connected(&call_states_b, "callee replacement call").await;
    wait_for_connected(&call_states_replacement_a, "replacement caller").await;

    client_b.telepathy.end_call().await;
    replacement_client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
