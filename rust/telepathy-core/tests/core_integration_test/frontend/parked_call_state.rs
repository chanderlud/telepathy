use crate::harness::{
    CallbackSpec, DEFAULT_SAMPLE_RATE, Gate, TwoClientShutdownGuard, assert_call_slot_idle,
    build_client, build_client_with, init_test_tracing, shared_relay_map, wait_for_connected,
    wait_for_sessions, wait_for_slot_idle,
};
use iroh::SecretKey;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CodecConfig, Contact};

#[tokio::test(flavor = "multi_thread")]
async fn parked_connected_callback_does_not_block_end_call() {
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
    let connected_gate_a = Gate::default();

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
            connected_gate: Some(connected_gate_a.clone()),
            ..Default::default()
        },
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

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");

    connected_gate_a.wait_entered().await;

    let active_snapshot = client_a.telepathy.call_slot().snapshot();
    assert_eq!(
        active_snapshot.state,
        CallSlotState::ActiveDirect,
        "slot should be ActiveDirect while Connected is parked; got {active_snapshot:?}"
    );
    assert_eq!(active_snapshot.direct_peer, Some(peer_id_b));

    // A controller that awaited the parked callback would never see the hang-up.
    tokio::time::timeout(Duration::from_secs(15), client_a.telepathy.end_call())
        .await
        .expect("end_call must return promptly even when the direct Connected callback is parked");

    // `end_call` also returns when its own timeout runs out, so check the slot itself.
    wait_for_slot_idle(&client_a, &peer_id_b.to_string()).await;
    assert_call_slot_idle(
        &client_a,
        "slot must be Idle once end_call returns; a stuck controller would leave it ActiveDirect",
    );

    connected_gate_a.release();

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn parked_call_ended_callback_does_not_wedge_slot_ownership() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("wedge-client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("wedge-client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_id_b = contact_b.get_peer_id();

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let call_ended_gate_a = Gate::default();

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
            call_ended_gate: Some(call_ended_gate_a.clone()),
            ..Default::default()
        },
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

    let _shutdown_guard = TwoClientShutdownGuard {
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
        .expect("client_a should start the outgoing call");
    wait_for_connected(&call_states_a, "parked_call_ended_wedge_test").await;

    let active_snapshot = client_a.telepathy.call_slot().snapshot();
    assert_eq!(
        active_snapshot.state,
        CallSlotState::ActiveDirect,
        "slot should be ActiveDirect while the call is up; got {active_snapshot:?}"
    );
    assert_eq!(active_snapshot.direct_peer, Some(peer_id_b));

    // The slot must be released before `CallEnded` is delivered, so that a parked
    // callback cannot hold it.
    tokio::time::timeout(Duration::from_secs(15), client_b.telepathy.end_call())
        .await
        .expect("client_b end_call must return promptly");

    tokio::time::timeout(Duration::from_secs(15), call_ended_gate_a.wait_entered())
        .await
        .expect("client_a must observe CallEnded from client_b's hangup");

    wait_for_slot_idle(&client_a, &peer_id_b.to_string()).await;
    assert_call_slot_idle(
        &client_a,
        "client_a's slot must be Idle while the CallEnded callback is parked; \
         a regression would leave it ActiveDirect and wedge a fresh call",
    );

    tokio::time::timeout(
        Duration::from_secs(15),
        client_a.telepathy.start_call(&contact_b),
    )
    .await
    .expect("client_a should start a fresh call after the previous slot was released")
    .expect("client_a fresh start_call should succeed");

    call_ended_gate_a.release();
    tokio::time::timeout(Duration::from_secs(15), client_a.telepathy.end_call())
        .await
        .expect("client_a fresh-call end_call must return promptly");
    wait_for_slot_idle(&client_a, &peer_id_b.to_string()).await;
}
