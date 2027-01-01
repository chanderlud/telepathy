use crate::harness::{
    DEFAULT_SAMPLE_RATE, PendingAcceptProbe, assert_no_busy_end,
    assert_no_call_ended_before_connected, build_client, build_client_with_accept_probe,
    call_state_snapshot, init_test_tracing, shared_relay_map, wait_for_connected,
    wait_for_sessions, wait_for_slot_idle,
};
use iroh::SecretKey;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_idempotent_retry_preserves_original_pending_call_generation() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("retry-client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("retry-client-b".to_string(), key_b.public().to_string())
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
        .expect("original outgoing call should start");
    accept_probe_b.wait_opened().await;

    let original_owner = client_a.telepathy.call_slot().snapshot();
    assert_eq!(original_owner.state, CallSlotState::PendingOutgoing);
    assert_eq!(original_owner.direct_peer, Some(contact_b.get_peer_id()));

    let retry_operation = CancellationToken::new();
    let retry = client_a
        .telepathy
        .start_call_with_operation(&contact_b, &retry_operation);
    tokio::pin!(retry);
    // Initiate the retry while the original offer is still open. An in-memory
    // directory read may complete in the first poll, so cancellation need not win.
    let first_poll = std::future::poll_fn(|cx| Poll::Ready(retry.as_mut().poll(cx))).await;
    retry_operation.cancel();
    match first_poll {
        Poll::Pending => retry.await,
        Poll::Ready(result) => result,
    }
    .expect("retry should complete without disturbing the original offer");

    let owner_after_retry = client_a.telepathy.call_slot().snapshot();
    assert_eq!(
        owner_after_retry, original_owner,
        "cancelling a matched retry must not release or replace original call ownership"
    );

    client_b
        .telepathy
        .start_call(&contact_a)
        .await
        .expect("peer should be able to complete original pending call");
    wait_for_connected(&call_states_a, "original caller").await;
    wait_for_connected(&call_states_b, "peer").await;

    let connected_owner = client_a.telepathy.call_slot().snapshot();
    assert_eq!(connected_owner.state, CallSlotState::ActiveDirect);
    assert_eq!(connected_owner.direct_peer, original_owner.direct_peer);
    assert_eq!(
        connected_owner.generation, original_owner.generation,
        "original call must retain its generation through cancelled matched retry"
    );

    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn repeated_start_call_same_outgoing_does_not_queue_stale_permit() {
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

    let prompts_b = PendingAcceptProbe::default();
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
        prompts_b.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("first start_call should succeed");
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("second start_call to same peer must succeed as an idempotent local start");
    // Bob answers only now, because a start during the running call would be refused.
    prompts_b.accept();

    wait_for_connected(&call_states_a, "alice").await;
    wait_for_connected(&call_states_b, "bob").await;

    let states_a = call_state_snapshot(&call_states_a);
    let states_b = call_state_snapshot(&call_states_b);
    assert_no_busy_end(&states_a, "alice");
    assert_no_busy_end(&states_b, "bob");
    assert_no_call_ended_before_connected(&states_a, "alice");
    assert_no_call_ended_before_connected(&states_b, "bob");

    client_a.telepathy.end_call().await;

    wait_for_slot_idle(&client_a, &contact_b.peer_id.to_string()).await;

    // A phantom second dial would re-acquire the slot within a few hundred milliseconds.
    sleep(Duration::from_secs(2)).await;

    let final_snapshot = client_a.telepathy.call_slot().snapshot();
    assert_eq!(
        final_snapshot.state,
        CallSlotState::Idle,
        "slot must remain Idle after the call ended; a stale second start_call permit would have re-acquired it for a phantom negotiation. snapshot={:?}",
        final_snapshot
    );

    let states_a_after = call_state_snapshot(&call_states_a);
    let connected_count = states_a_after
        .iter()
        .filter(|state| matches!(state, CallState::Connected))
        .count();
    assert_eq!(
        connected_count, 1,
        "exactly one Connected event should be observed; got {connected_count} in {states_a_after:?}"
    );

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
