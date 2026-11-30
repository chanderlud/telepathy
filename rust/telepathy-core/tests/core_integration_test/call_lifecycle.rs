use super::common;
use super::common::{
    CallEndedPark, CallbackCapturingAudioHost, ClientHarness, ConnectedCallbackGate,
    DEFAULT_SAMPLE_RATE, DeviceSelectionOperation, DeviceSelectionProbe, InputSampleRateGate,
    MOCK_DEVICE_ID, ManagerLifecycle, OutputOpenGate, PendingAcceptProbe, StreamErrorProbe,
    TwoClientShutdownGuard, assert_call_slot_idle, assert_no_busy_end,
    assert_no_call_ended_before_connected, build_client, build_client_with_accept_probe,
    build_client_with_call_ended_park, build_client_with_connected_gate, build_client_with_options,
    build_client_with_options_and_initial_contacts, call_state_snapshot, init_test_tracing,
    log_lines_containing, shared_relay_map, wait_for_active_transport, wait_for_connected,
    wait_for_log_line, wait_for_sessions, wait_for_slot_idle, wait_for_slot_owned_by,
    wait_for_stable_session_pair,
};

use iroh::{PublicKey, SecretKey};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;
use telepathy_audio::devices::{AudioHost, MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::state::{CallSlotAcquireResult, CallSlotState};
use telepathy_core::types::Contact;
use telepathy_core::types::{CallState, CodecConfig, SessionStatus};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_start_call_before_acquisition_leaves_slot_idle() {
    init_test_tracing();
    let client = build_client(
        shared_relay_map(),
        SecretKey::generate(),
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let contact = Contact::new(
        "cancelled peer".to_string(),
        SecretKey::generate().public().to_string(),
    )
    .expect("contact should be valid");

    client
        .telepathy
        .start_call_with_operation(&contact, &cancelled)
        .await
        .expect("a cancelled operation is a successful no-op");

    assert_call_slot_idle(
        &client,
        "cancelling before direct-call acquisition must leave the slot idle",
    );
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn start_call_waits_for_trusted_session_attempt_and_cancellation_leaves_no_call() {
    init_test_tracing();
    let key_a = SecretKey::generate();
    let contact_b = Contact::new(
        "unavailable peer".to_string(),
        SecretKey::generate().public().to_string(),
    )
    .expect("contact should be valid");
    let peer_b = contact_b.get_peer_id();
    let client = build_client(
        shared_relay_map(),
        key_a,
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;

    // The peer is unreachable, so an unparked dial emits `Connecting`, fails
    // every retry within milliseconds, and overwrites it with `Inactive`.
    // Parking the `Connecting` callback holds the dial task (and therefore the
    // trusted session attempt) in flight until the test releases it.
    client.session_status_probe.park_connecting();
    client.telepathy.start_session(&contact_b).await;
    let operation = CancellationToken::new();
    let call = client
        .telepathy
        .start_call_with_operation(&contact_b, &operation);
    tokio::pin!(call);

    client
        .session_status_probe
        .wait_for(peer_b.as_bytes(), SessionStatus::Connecting)
        .await;

    let second_poll =
        std::future::poll_fn(|context| Poll::Ready(call.as_mut().poll(context))).await;
    assert!(
        matches!(second_poll, Poll::Pending),
        "start_call must remain pending while the trusted session attempt is still in flight"
    );

    operation.cancel();
    call.await
        .expect("cancelling while waiting for a session should be a no-op");
    assert_call_slot_idle(
        &client,
        "cancelling while waiting for session availability must not claim a call slot",
    );
    client.session_status_probe.release_connecting();
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_wakes_waiting_start_call_without_claiming_call_slot() {
    init_test_tracing();
    let key_a = SecretKey::generate();
    let contact_b = Contact::new(
        "shutdown peer".to_string(),
        SecretKey::generate().public().to_string(),
    )
    .expect("contact should be valid");
    let peer_b = contact_b.get_peer_id();
    let client = build_client(
        shared_relay_map(),
        key_a,
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;

    // Park the dial inside its `Connecting` callback so the trusted attempt
    // cannot fail on its own: only shutdown can resolve the waiting start_call.
    client.session_status_probe.park_connecting();
    client.telepathy.start_session(&contact_b).await;
    client
        .session_status_probe
        .wait_for(peer_b.as_bytes(), SessionStatus::Connecting)
        .await;

    let call = client.telepathy.start_call(&contact_b);
    tokio::pin!(call);
    let first_poll = std::future::poll_fn(|context| Poll::Ready(call.as_mut().poll(context))).await;
    assert!(
        matches!(first_poll, Poll::Pending),
        "start_call must wait on an in-flight direct session attempt"
    );
    assert_call_slot_idle(
        &client,
        "waiting for an unreachable session must not claim the call slot",
    );

    // Drive shutdown alongside the waiting call. The dial is still parked, so
    // the call can only resolve because shutdown terminalized the attempt.
    let shutdown = client.telepathy.shutdown();
    tokio::pin!(shutdown);
    let mut shutdown_finished = false;
    let call_result = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            tokio::select! {
                result = call.as_mut() => break result,
                () = shutdown.as_mut(), if !shutdown_finished => shutdown_finished = true,
            }
        }
    })
    .await
    .expect("shutdown must wake the waiting start_call while its dial is still parked");
    let error = call_result.expect_err("shutdown must not create a call");
    assert_eq!(
        error.to_string(),
        "No session found for contact",
        "shutdown must end the waiting call attempt as having no session"
    );

    client.session_status_probe.release_connecting();
    if !shutdown_finished {
        tokio::time::timeout(Duration::from_secs(5), shutdown)
            .await
            .expect("shutdown should complete once the parked dial is released");
    }
    assert_call_slot_idle(
        &client,
        "shutdown must leave the call slot idle after waking start_call",
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn start_call_without_trusted_attempt_returns_no_session_promptly() {
    init_test_tracing();
    let client = build_client(
        shared_relay_map(),
        SecretKey::generate(),
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    let absent = Contact::new(
        "absent peer".to_string(),
        SecretKey::generate().public().to_string(),
    )
    .expect("contact should be valid");

    let error = tokio::time::timeout(Duration::from_secs(1), client.telepathy.start_call(&absent))
        .await
        .expect("an absent peer without a trusted attempt must not wait")
        .expect_err("absent peer should not start a call");
    assert!(
        error.to_string().contains("No session"),
        "expected NoSessionForContact, got {error}"
    );
    assert_call_slot_idle(&client, "absent peer must leave the call slot idle");
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn closed_session_sender_terminalizes_its_attempt() {
    init_test_tracing();
    let client = build_client(
        shared_relay_map(),
        SecretKey::generate(),
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    let contact = Contact::new(
        "closed sender peer".to_string(),
        SecretKey::generate().public().to_string(),
    )
    .expect("contact should be valid");

    client.telepathy.shutdown().await;
    assert!(
        client.telepathy.try_start_session(&contact).await.is_err(),
        "a closed manager sender must report RuntimeNotReady instead of stranding an attempt"
    );
    let error = tokio::time::timeout(
        Duration::from_secs(1),
        client.telepathy.start_call(&contact),
    )
    .await
    .expect("terminal closed-sender attempt must not leave start_call waiting")
    .expect_err("closed sender cannot establish a session");
    assert!(
        error.to_string().contains("Runtime not ready") || error.to_string().contains("No session")
    );
    assert_call_slot_idle(&client, "closed sender must not leave a latent call slot");
}

#[tokio::test(flavor = "multi_thread")]
async fn self_session_request_terminalizes_without_stranding_start_call() {
    init_test_tracing();
    let identity = SecretKey::generate();
    let self_contact = Contact::new("self".to_string(), identity.public().to_string())
        .expect("self contact should be valid");
    let client = build_client(
        shared_relay_map(),
        identity,
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;

    client.telepathy.start_session(&self_contact).await;
    let error = tokio::time::timeout(
        Duration::from_secs(1),
        client.telepathy.start_call(&self_contact),
    )
    .await
    .expect("self-dial terminalization must wake start_call")
    .expect_err("self dial must not create a session");
    assert!(error.to_string().contains("No session"));
    assert_call_slot_idle(&client, "self dial must leave no call slot");
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn public_start_session_then_start_call_waits_for_publication_and_connects() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("publication-a".to_string(), key_a.public().to_string())
        .expect("contact a should be valid");
    let contact_b = Contact::new("publication-b".to_string(), key_b.public().to_string())
        .expect("contact b should be valid");
    let states_a = Arc::new(Mutex::new(Vec::new()));
    let states_b = Arc::new(Mutex::new(Vec::new()));
    let accept_probe = PendingAcceptProbe::default();
    let client_a = build_client_with_options_and_initial_contacts(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        vec![],
        &codec,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        states_a.clone(),
        None,
        ManagerLifecycle::Single,
    )
    .await;
    let client_b = build_client_with_options_and_initial_contacts(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        vec![],
        &codec,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        states_b.clone(),
        Some(accept_probe.clone()),
        ManagerLifecycle::Single,
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("start_call must wait for the public session attempt to publish");
    accept_probe.wait_opened().await;
    client_b
        .telepathy
        .start_call(&contact_a)
        .await
        .expect("callee should accept the published session call");
    wait_for_connected(&states_a, "publication caller").await;
    wait_for_connected(&states_b, "publication callee").await;

    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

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

    let original_owner = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("original pending call slot snapshot should succeed");
    assert_eq!(original_owner.state, CallSlotState::PendingOutgoing);
    assert_eq!(original_owner.direct_peer, Some(contact_b.get_peer_id()));

    // Hold the session map write lock so manually polling the retry proves it has
    // observed its initial non-cancelled state and is waiting before acquisition.
    let session_lock = client_a.telepathy.inner.session_states.write().await;
    let retry_operation = CancellationToken::new();
    let retry = client_a
        .telepathy
        .start_call_with_operation(&contact_b, &retry_operation);
    tokio::pin!(retry);
    let first_poll =
        std::future::poll_fn(|context| Poll::Ready(retry.as_mut().poll(context))).await;
    assert!(
        matches!(first_poll, Poll::Pending),
        "retry must wait for the session lock after passing its initial cancellation check"
    );
    retry_operation.cancel();
    drop(session_lock);

    retry
        .await
        .expect("cancelled idempotent retry should complete without error");

    let owner_after_retry = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("call slot snapshot should succeed after retry cancellation");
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

    let connected_owner = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("connected call slot snapshot should succeed");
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
async fn call_simultaneous_dial_matches_pending_incoming_and_connects() {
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
    assert_eq!(accept_probe_b.opened.load(Relaxed), 1);
    assert_eq!(accept_probe_b.cancelled.load(Relaxed), 1);

    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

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
        .inner
        .session_states
        .read()
        .await
        .get(&peer_b)
        .map(|state| state.id())
        .expect("client a should register the predecessor session");

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("client a should start the pending outgoing call");
    predecessor_accept_probe.wait_opened().await;
    let pending_owner = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("pending outgoing call slot snapshot should succeed");
    assert_eq!(pending_owner.state, CallSlotState::PendingOutgoing);
    assert_eq!(pending_owner.direct_peer, Some(peer_b));

    let session_lock = client_a.telepathy.inner.session_states.write().await;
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

    predecessor_client_b.telepathy.shutdown().await;
    drop(session_lock);

    wait_for_stable_session_pair(
        &client_a,
        &peer_b,
        &replacement_client_b,
        &peer_a,
        Some(predecessor_id),
    )
    .await;
    let replacement_owner = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("replacement call slot snapshot should succeed");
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

    let connected_owner = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("connected replacement call slot snapshot should succeed");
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
        .inner
        .session_states
        .read()
        .await
        .get(&peer_a)
        .map(|state| state.id())
        .expect("callee should register predecessor session");

    predecessor_client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("predecessor should start incoming call");
    accept_probe_b.wait_opened().await;
    let pending_owner = client_b
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("callee pending slot snapshot should succeed");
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
    accept_probe_b.wait_cancelled().await;

    let after_predecessor = client_b
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("callee slot snapshot should succeed after predecessor cleanup");
    if after_predecessor != pending_owner {
        replacement_client_a.telepathy.shutdown().await;
        client_b.telepathy.shutdown().await;
    }
    assert_eq!(
        after_predecessor, pending_owner,
        "stale incoming owner must not release generation retained by replacement session"
    );

    replacement_client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("replacement should match retained incoming generation");
    accept_probe_b.wait_opened_count(2).await;
    let replacement_owner = client_b
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("replacement-matched slot snapshot should succeed");
    assert_eq!(replacement_owner, pending_owner);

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

#[tokio::test(flavor = "multi_thread")]
async fn deferred_collision_before_prompt_preserves_original_call() {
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
        "incoming-collision-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "incoming-collision-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let replacement_accept_probe = PendingAcceptProbe::default();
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
    let predecessor_client_b = build_client(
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
    predecessor_client_b
        .telepathy
        .start_session(&contact_a)
        .await;
    wait_for_sessions(&client_a, &contact_b, &predecessor_client_b, &contact_a).await;

    let predecessor_id = client_a
        .telepathy
        .inner
        .session_states
        .read()
        .await
        .get(&peer_b)
        .map(|state| state.id())
        .expect("client a should register the predecessor session");

    let predecessor_session_lock = predecessor_client_b
        .telepathy
        .inner
        .session_states
        .write()
        .await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("original caller should start the pending outgoing call");
    let pending_owner = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("pending outgoing call slot snapshot should succeed");
    assert_eq!(pending_owner.state, CallSlotState::PendingOutgoing);
    assert_eq!(pending_owner.direct_peer, Some(peer_b));

    let session_lock = client_a.telepathy.inner.session_states.write().await;
    let lookup_count = client_a.contact_lookup_probe.count(peer_b.as_bytes());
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
        Arc::new(Mutex::new(Vec::new())),
        replacement_accept_probe.clone(),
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
    client_a
        .contact_lookup_probe
        .wait_for(peer_b.as_bytes(), lookup_count + 1)
        .await;

    let predecessor_shutdown = predecessor_client_b.telepathy.shutdown();
    tokio::pin!(predecessor_shutdown);
    let shutdown_poll =
        std::future::poll_fn(|context| Poll::Ready(predecessor_shutdown.as_mut().poll(context)))
            .await;
    assert!(
        matches!(shutdown_poll, Poll::Pending),
        "predecessor shutdown must wait behind the held session lock"
    );
    drop(predecessor_session_lock);
    predecessor_shutdown.await;
    drop(session_lock);

    wait_for_stable_session_pair(
        &client_a,
        &peer_b,
        &replacement_client_b,
        &peer_a,
        Some(predecessor_id),
    )
    .await;
    replacement_accept_probe.wait_opened().await;

    let prompted_owner = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("caller slot snapshot should succeed after replacement prompt");
    assert_eq!(
        prompted_owner, pending_owner,
        "original outgoing ownership must survive collision through replacement prompt"
    );
    assert_eq!(replacement_accept_probe.opened.load(Relaxed), 1);
    assert!(
        !call_state_snapshot(&call_states_a)
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(_, _))),
        "collision replacement must not terminalize the original outgoing call"
    );

    client_a.telepathy.end_call().await;
    replacement_accept_probe.wait_cancelled().await;
    assert_call_slot_idle(
        &client_a,
        "caller slot must release after ending retained call",
    );
    assert_call_slot_idle(
        &replacement_client_b,
        "replacement callee slot must release before prompt cancellation is visible",
    );
    replacement_client_b.telepathy.shutdown().await;
    client_a.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn aborted_deferred_collision_terminalizes_original_call_once() {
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
    let contact_a = Contact::new("candidate-abort-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("candidate-abort-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let predecessor_accept_probe = PendingAcceptProbe::default();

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
        predecessor_accept_probe,
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    predecessor_client_b
        .telepathy
        .start_session(&contact_a)
        .await;
    wait_for_sessions(&client_a, &contact_b, &predecessor_client_b, &contact_a).await;

    let predecessor_session_lock = predecessor_client_b
        .telepathy
        .inner
        .session_states
        .write()
        .await;
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("original caller should start the pending call");
    let pending_owner = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("pending outgoing call slot snapshot should succeed");
    assert_eq!(pending_owner.state, CallSlotState::PendingOutgoing);
    assert_eq!(pending_owner.direct_peer, Some(peer_b));

    let session_lock = client_a.telepathy.inner.session_states.write().await;
    let lookup_count = client_a.contact_lookup_probe.count(peer_b.as_bytes());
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
        Arc::new(Mutex::new(Vec::new())),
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
    client_a
        .contact_lookup_probe
        .wait_for(peer_b.as_bytes(), lookup_count + 1)
        .await;
    drop(session_lock);
    let post_install_lock = client_a.telepathy.inner.session_states.write().await;

    replacement_client_b.telepathy.shutdown().await;
    drop(post_install_lock);

    let predecessor_shutdown = predecessor_client_b.telepathy.shutdown();
    tokio::pin!(predecessor_shutdown);
    let shutdown_poll =
        std::future::poll_fn(|context| Poll::Ready(predecessor_shutdown.as_mut().poll(context)))
            .await;
    assert!(
        matches!(shutdown_poll, Poll::Pending),
        "predecessor shutdown must wait behind the held session lock"
    );
    drop(predecessor_session_lock);
    predecessor_shutdown.await;

    client_a
        .session_status_probe
        .wait_for(peer_b.as_bytes(), SessionStatus::Inactive)
        .await;

    assert_call_slot_idle(
        &client_a,
        "aborted candidate must release original pending outgoing ownership",
    );
    let states_a = call_state_snapshot(&call_states_a);
    let terminal_states: Vec<_> = states_a
        .iter()
        .filter(|state| matches!(state, CallState::CallEnded(_, _)))
        .collect();
    assert_eq!(
        terminal_states.len(),
        1,
        "aborted candidate must emit exactly one terminal state; states={states_a:?}"
    );
    assert!(matches!(
        terminal_states[0],
        CallState::CallEnded(message, true)
            if message == "candidate-abort-b did not accept the call because the session was stopped"
    ));

    client_a.telepathy.shutdown().await;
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

    // First outgoing dial moves the slot to PendingOutgoing.
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("first start_call should succeed");
    // Second outgoing dial: must be an idempotent match — Ok(()), no extra notify.
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("second start_call to same peer must succeed as an idempotent local start");

    wait_for_connected(&call_states_a, "alice").await;
    wait_for_connected(&call_states_b, "bob").await;

    let states_a = call_state_snapshot(&call_states_a);
    let states_b = call_state_snapshot(&call_states_b);
    assert_no_busy_end(&states_a, "alice");
    assert_no_busy_end(&states_b, "bob");
    assert_no_call_ended_before_connected(&states_a, "alice");
    assert_no_call_ended_before_connected(&states_b, "bob");

    // End the call cleanly. With the bug, the second start_call's queued permit would
    // re-enter negotiate_outgoing_call after the slot becomes Idle.
    client_a.telepathy.end_call().await;

    wait_for_slot_idle(&client_a, &contact_b.peer_id.to_string()).await;

    // Stability window: a phantom second dial would re-acquire the slot within a few
    // hundred ms. Without the bug, the slot must remain Idle because no permit was queued.
    sleep(Duration::from_secs(2)).await;

    let final_snapshot = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("call slot snapshot should succeed after teardown");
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

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    // Drive an outgoing dial through the public `start_call` API.
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");

    // Confirm we are exercising the real acquisition path, not a bypass.
    let before = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("call slot snapshot should succeed while pending");
    assert_eq!(
        before.state,
        CallSlotState::PendingOutgoing,
        "slot should be PendingOutgoing after start_call; got {before:?}"
    );
    assert_eq!(before.direct_peer, Some(peer_id_b));

    // Terminal teardown via `shutdown` -> `reset_sessions`. Per-session
    // `release_pending` no-ops on the empty post-drain map; deterministic
    // `clear_pending_direct` is what actually clears the slot.
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;

    // Per-session teardown runs asynchronously; re-check after a beat to catch a
    // delayed teardown re-pending the slot.
    wait_for_slot_idle(&client_a, &peer_id_b.to_string()).await;
    sleep(Duration::from_millis(200)).await;

    let after = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("call slot snapshot should succeed after reset_sessions");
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

    // Drive the call through the public `start_call` API on Alice. Bob's session
    // task receives the `Hello`, runs `is_session_still_current`, acquires
    // `PendingIncoming`, and shows the accept prompt (blocked by the probe).
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");
    accept_probe_b.wait_opened().await;

    let before = client_b
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("call slot snapshot should succeed while pending incoming");
    assert_eq!(
        before.state,
        CallSlotState::PendingIncoming,
        "slot should be PendingIncoming after the Hello arrived; got {before:?}"
    );
    assert_eq!(before.direct_peer, Some(peer_id_a));

    // `reset_sessions` cancels the session's `stop_session` token and drains
    // `session_states`; cancellation reaches the prompt, the session returns
    // `SessionStopped`, and `clear_pending_direct` must leave the slot `Idle`.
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

    let after = client_b
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("call slot snapshot should succeed after reset_sessions");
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
    let caller_pending = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("caller slot snapshot should succeed");
    assert_eq!(caller_pending.state, CallSlotState::PendingOutgoing);
    assert_eq!(caller_pending.direct_peer, Some(peer_b));
    let callee_pending = client_b
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("callee slot snapshot should succeed");
    assert_eq!(callee_pending.state, CallSlotState::PendingIncoming);
    assert_eq!(callee_pending.direct_peer, Some(peer_a));

    client_b.telepathy.shutdown().await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let caller_states = call_state_snapshot(&call_states_a);
        let terminal_observed = caller_states
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(_, true)));
        let slot_idle =
            client_a.telepathy.inner.core_state.call_slot.current() == CallSlotState::Idle;
        let session_inactive = !client_a.is_active.load(Relaxed)
            && !client_a
                .telepathy
                .inner
                .session_states
                .read()
                .await
                .contains_key(&peer_b);
        if terminal_observed && slot_idle && session_inactive
            || tokio::time::Instant::now() >= deadline
        {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }

    let caller_states = call_state_snapshot(&call_states_a);
    let caller_slot = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("final caller slot snapshot should succeed");
    let caller_session_present = client_a
        .telepathy
        .inner
        .session_states
        .read()
        .await
        .contains_key(&peer_b);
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

    let after = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("call slot snapshot should succeed after reset_sessions");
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
    let peer_id_b = contact_b.get_peer_id();

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));

    // `client_a` needs a multi-lifecycle mock; `client_b` uses the standard
    // single-lifecycle builder.
    let client_a = build_client_with_options(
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
        None,
        ManagerLifecycle::Restartable,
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

    // `client_b`'s mock pins `manager_state` to a single lifecycle, so a
    // panic elsewhere would leave an unmet `Stopped` expectation. The
    // guard keeps the diagnostic chain clean.
    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    // `restart_manager` rejects a non-idle slot; drain any in-flight dial first.
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");
    client_a.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_id_b.to_string()).await;

    let pre_restart_session_id = client_a
        .telepathy
        .inner
        .session_states
        .read()
        .await
        .get(&peer_id_b)
        .map(|s| s.id())
        .expect("client_a should have a session for contact_b before restart");

    // Timeout: a regression that hangs waiting for the new `manager_active`
    // notification would stall the test.
    tokio::time::timeout(
        Duration::from_secs(15),
        client_a.telepathy.restart_manager(),
    )
    .await
    .expect("restart_manager should not hang waiting for the new manager to come online")
    .expect("restart_manager should succeed while the slot is idle");

    let after_restart = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("call slot snapshot should succeed after restart");
    assert_eq!(
        after_restart.state,
        CallSlotState::Idle,
        "call slot must be Idle after restart_manager; got {after_restart:?}"
    );
    assert_eq!(
        after_restart.direct_peer, None,
        "no peer should own the slot after restart_manager; got {after_restart:?}"
    );

    // Wait for the full post-restart session pair to stabilize; `restart_manager`
    // re-spawns asynchronously after the new manager activates and `client_b`'s
    // pre-restart transport may still be tearing down.
    wait_for_stable_session_pair(
        &client_a,
        &peer_id_b,
        &client_b,
        &contact_a.get_peer_id(),
        Some(pre_restart_session_id),
    )
    .await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("start_call after restart_manager should succeed");

    wait_for_slot_owned_by(&client_a, &peer_id_b).await;

    client_a.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_id_b.to_string()).await;

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_start_call_releases_only_acquisition_time_ownership_not_post_acquisition_state()
{
    init_test_tracing();

    let client = build_client(
        shared_relay_map(),
        SecretKey::generate(),
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;

    let peer = SecretKey::generate().public();
    let call_slot = client.telepathy.inner.core_state.call_slot.clone();

    // `start_call_with_operation`'s acquisition path: claim the pending outgoing
    // slot and capture its ownership snapshot under a single lock hold.
    let (result, owner) = call_slot
        .try_acquire_or_match_with_owner(CallSlotState::PendingOutgoing, peer)
        .expect("acquisition on an idle slot should succeed");
    assert_eq!(result, CallSlotAcquireResult::Acquired);
    let acquisition_snapshot = owner.expect("Acquired result must carry an ownership snapshot");
    assert_eq!(acquisition_snapshot.state, CallSlotState::PendingOutgoing);
    assert_eq!(acquisition_snapshot.direct_peer, Some(peer));
    let acquisition_generation = acquisition_snapshot.generation;

    // Reproduce the post-acquisition transition `call_handshake` performs once
    // the peer accepts. `transition_pending_to_active_for_peer` preserves the
    // generation, so a non-atomic snapshot captured after this transition would
    // share the acquisition generation but report `ActiveDirect` — the exact
    // stale-owner race the atomic acquisition eliminates.
    assert!(
        call_slot
            .transition_pending_to_active_for_peer(peer)
            .unwrap(),
        "pending slot must transition to ActiveDirect for the acquiring peer"
    );

    let after_transition = call_slot
        .snapshot()
        .expect("snapshot after transition should succeed");
    assert_eq!(after_transition.state, CallSlotState::ActiveDirect);
    assert_eq!(after_transition.direct_peer, Some(peer));
    assert_eq!(
        after_transition.generation, acquisition_generation,
        "transition_pending_to_active_for_peer must preserve the acquisition generation"
    );

    // The cancellation path in `start_call_with_operation` releases only against
    // the acquisition-time snapshot. The state mismatch (PendingOutgoing vs
    // ActiveDirect) is what the atomic snapshot guarantees it always observes.
    let released = call_slot
        .release_if_match(acquisition_snapshot)
        .expect("release_if_match should not error");
    assert!(
        !released,
        "cancelling the original operation must not release the active slot a \
         concurrent handshake transitioned to after acquisition; the atomic \
         acquisition-time snapshot must not match the post-transition state"
    );

    let final_snapshot = call_slot.snapshot().expect("final snapshot should succeed");
    assert_eq!(final_snapshot.state, CallSlotState::ActiveDirect);
    assert_eq!(final_snapshot.direct_peer, Some(peer));
    assert_eq!(final_snapshot.generation, acquisition_generation);

    call_slot.release().expect("cleanup release should succeed");
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_start_call_releases_only_acquisition_time_ownership_not_replacement_generation()
{
    init_test_tracing();

    let client = build_client(
        shared_relay_map(),
        SecretKey::generate(),
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;

    let peer_a = SecretKey::generate().public();
    let peer_b = SecretKey::generate().public();
    let call_slot = client.telepathy.inner.core_state.call_slot.clone();

    let (result, owner_a) = call_slot
        .try_acquire_or_match_with_owner(CallSlotState::PendingOutgoing, peer_a)
        .expect("acquisition for peer_a on an idle slot should succeed");
    assert_eq!(result, CallSlotAcquireResult::Acquired);
    let acquisition_snapshot = owner_a.expect("Acquired result must carry an ownership snapshot");
    let acquisition_generation = acquisition_snapshot.generation;

    // Release peer_a and re-acquire for peer_b, mirroring the replacement path
    // `start_call_with_operation`'s cancellation must not clobber: the new owner
    // gets a fresh generation.
    call_slot.release().expect("release should succeed");
    let (result, owner_b) = call_slot
        .try_acquire_or_match_with_owner(CallSlotState::PendingOutgoing, peer_b)
        .expect("re-acquisition for peer_b on an idle slot should succeed");
    assert_eq!(result, CallSlotAcquireResult::Acquired);
    let replacement_snapshot =
        owner_b.expect("re-Acquired result must carry an ownership snapshot");
    assert_ne!(
        replacement_snapshot.generation, acquisition_generation,
        "replacement acquisition must bump the generation"
    );

    let released = call_slot
        .release_if_match(acquisition_snapshot)
        .expect("release_if_match should not error");
    assert!(
        !released,
        "cancelling the original operation must not release a replacement \
         acquisition's slot (different generation)"
    );

    let final_snapshot = call_slot.snapshot().expect("final snapshot should succeed");
    assert_eq!(final_snapshot.state, CallSlotState::PendingOutgoing);
    assert_eq!(final_snapshot.direct_peer, Some(peer_b));
    assert_eq!(final_snapshot.generation, replacement_snapshot.generation);

    call_slot.release().expect("cleanup release should succeed");
    client.telepathy.shutdown().await;
}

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
    let connected_gate_a = ConnectedCallbackGate::new();

    let client_a = build_client_with_connected_gate(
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
        connected_gate_a.clone(),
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

    // Block until the direct-call controller parks on the Connected callback.
    // The controller is now in `deliver_callback_against_teardown`, holding the
    // ActiveDirect slot for peer_b without entering its event loop.
    connected_gate_a.wait_for_connected().await;

    let active_snapshot = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("active slot snapshot should succeed while Connected is parked");
    assert_eq!(
        active_snapshot.state,
        CallSlotState::ActiveDirect,
        "slot should be ActiveDirect while Connected is parked; got {active_snapshot:?}"
    );
    assert_eq!(active_snapshot.direct_peer, Some(peer_id_b));

    // The deadlock regression: without `deliver_callback_against_teardown`
    // racing teardown against the parked callback, `end_call` would never
    // observe its `end_call` notification and `wait_for_release` would hang
    // forever. Bound the wait to catch the regression deterministically.
    tokio::time::timeout(Duration::from_secs(15), client_a.telepathy.end_call())
        .await
        .expect("end_call must return promptly even when the direct Connected callback is parked");

    // `end_call` returning is not sufficient: it must have returned BECAUSE the
    // slot was released, not because the bounded fallback fired. The slot must
    // be Idle here — a regression that returned early without releasing would
    // leave it ActiveDirect.
    wait_for_slot_idle(&client_a, &peer_id_b.to_string()).await;
    assert_call_slot_idle(
        &client_a,
        "slot must be Idle once end_call returns; a stuck controller would leave it ActiveDirect",
    );

    // Release the parked callback so any remaining controller bookkeeping can
    // drain before shutdown.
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
    let call_ended_park_a = CallEndedPark::new();

    let client_a = build_client_with_call_ended_park(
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
        call_ended_park_a.clone(),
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

    let active_snapshot = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("active slot snapshot should succeed once Connected is observed");
    assert_eq!(
        active_snapshot.state,
        CallSlotState::ActiveDirect,
        "slot should be ActiveDirect while the call is up; got {active_snapshot:?}"
    );
    assert_eq!(active_snapshot.direct_peer, Some(peer_id_b));

    // client_b hangs up. Its controller sends a Goodbye, which causes
    // client_a's controller to break with a terminal Notify outcome. With the
    // old ordering, client_a would deliver `CallEnded` BEFORE releasing the
    // slot, so the parked callback would wedge the slot at ActiveDirect.
    // The fix delivers `CallEnded` AFTER slot release, so the slot must
    // transition to Idle even while the callback remains parked.
    tokio::time::timeout(Duration::from_secs(15), client_b.telepathy.end_call())
        .await
        .expect("client_b end_call must return promptly");

    // Confirm the CallEnded observation actually arrived on client_a and is
    // parked. Without this guarantee the test would not exercise the wedge
    // path.
    tokio::time::timeout(
        Duration::from_secs(15),
        call_ended_park_a.wait_for_call_ended(),
    )
    .await
    .expect("client_a must observe CallEnded from client_b's hangup");

    // The decisive assertion: the slot is Idle even though the CallEnded
    // callback is still parked. The old ordering would leave it ActiveDirect.
    wait_for_slot_idle(&client_a, &peer_id_b.to_string()).await;
    assert_call_slot_idle(
        &client_a,
        "client_a's slot must be Idle while the CallEnded callback is parked; \
         a regression would leave it ActiveDirect and wedge a fresh call",
    );

    // A fresh call must be able to start on the now-Idle slot, proving the
    // previous parked callback does not hold backend ownership.
    tokio::time::timeout(
        Duration::from_secs(15),
        client_a.telepathy.start_call(&contact_b),
    )
    .await
    .expect("client_a should start a fresh call after the previous slot was released")
    .expect("client_a fresh start_call should succeed");

    // Drain the fresh call so the test can shut down cleanly. Release the
    // parked callback from the FIRST call first so any bookkeeping finishes.
    call_ended_park_a.release();
    tokio::time::timeout(Duration::from_secs(15), client_a.telepathy.end_call())
        .await
        .expect("client_a fresh-call end_call must return promptly");
    wait_for_slot_idle(&client_a, &peer_id_b.to_string()).await;
}

/// End-to-end coverage for the accept-prompt transfer: a simultaneous-dial glare
/// resolved with `session_collision_kept_new` must not cancel the callee's pending
/// prompt; the caller re-drives its Hello on the winning session, whose incoming
/// negotiation adopts the parked prompt. Accepting the original prompt then
/// connects the call, and no second prompt is ever raised.
#[tokio::test(flavor = "multi_thread")]
async fn outbound_collision_transfers_accept_prompt_and_completes_call() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    // Bob sorts before Alice so Bob's outbound (client) connection wins the
    // collision on Bob via `should_keep_new_session` — the glare geometry from
    // the system-test failure.
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_b.public() < key_a.public() {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new(
        "prompt-transfer-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "prompt-transfer-client-b".to_string(),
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

    // Park Bob's outbound dial at its Connecting emission so it stays in-flight
    // while Alice's dial installs the listener session on Bob.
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

    let listener_id = client_b
        .telepathy
        .inner
        .session_states
        .read()
        .await
        .get(&peer_a)
        .map(|state| state.id())
        .expect("bob should register the listener session");

    client_b.session_status_probe.release_connecting();
    wait_for_stable_session_pair(&client_b, &peer_a, &client_a, &peer_b, Some(listener_id)).await;

    accept_probe_b.accept();
    wait_for_connected(&call_states_a, "alice transferred call").await;
    wait_for_connected(&call_states_b, "bob transferred call").await;
    accept_probe_b.wait_accepted().await;

    assert_eq!(
        accept_probe_b.opened.load(Relaxed),
        1,
        "the original prompt must be transferred, not re-raised"
    );
    assert_eq!(
        accept_probe_b.cancelled.load(Relaxed),
        0,
        "the original prompt must survive the session replacement"
    );
    assert_no_call_ended_before_connected(&call_state_snapshot(&call_states_a), "alice");
    assert_no_call_ended_before_connected(&call_state_snapshot(&call_states_b), "bob");

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// Recreates `test_session_simultaneous_dial_then_call[iter-7-clean]` (CI run
/// 46290125181, sweep 1). Bob's own dial won the glare, so Bob parked Alice's
/// prompt and ended the listener session. Alice's side needed ~800ms over the
/// relay to turn Bob's dial into a session, but her caller gave the replacement a
/// fixed 500ms grace, ended the call ("session was stopped"), and released the
/// pending call. Nothing re-drove the offer, so Bob's accept expired unanswered.
///
/// Deterministic ordering: Alice's contact lookup for Bob's incoming dial is
/// parked, holding the accepted connection before it can become a session, for
/// longer than that fixed grace. Alice must keep her offer for the rest of its
/// own window and re-drive it once the replacement installs.
#[tokio::test(flavor = "multi_thread")]
async fn callee_replacement_keeps_caller_offer_until_slow_replacement_installs() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    // Bob sorts before Alice so Bob's outbound (client) dial wins the glare on
    // both sides, the geometry from the CI failure.
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_b.public() < key_a.public() {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new("Alicja Wiśniewska".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new(
        "Bartholomew O'Neill".to_string(),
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

    // Bob's dial stays in flight while Alice's dial installs the listener
    // session on Bob and her Hello opens Bob's prompt on it.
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

    // Let Bob's dial complete, but hold it on Alice's side right after its
    // handshake, the slow relay leg from the CI run.
    client_a.contact_lookup_probe.park_next(peer_b.as_bytes());
    client_b.session_status_probe.release_connecting();
    client_a.contact_lookup_probe.wait_parked().await;

    // Bob's own dial replaced the listener session mid-prompt.
    wait_for_log_line(
        &["session_stopped_during_accept_prompt", &peer_a.to_string()],
        "bob's listener session stopped during the prompt",
    )
    .await;

    // Outlast the caller's fixed 500ms replacement grace while Bob's dial is
    // still held on Alice's side.
    sleep(Duration::from_secs(2)).await;
    let early_end = call_state_snapshot(&call_states_a)
        .into_iter()
        .find(|state| matches!(state, CallState::CallEnded(..)));
    client_a.contact_lookup_probe.release_parked();
    assert!(
        early_end.is_none(),
        "alice must keep her offer while the callee's replacement dial is still arriving; got {early_end:?}"
    );

    accept_probe_b.accept();
    wait_for_connected(&call_states_a, "alice re-driven call").await;
    wait_for_connected(&call_states_b, "bob transferred call").await;

    assert_eq!(
        accept_probe_b.opened.load(Relaxed),
        1,
        "the original prompt must be transferred, not re-raised"
    );
    assert_eq!(
        accept_probe_b.cancelled.load(Relaxed),
        0,
        "the original prompt must survive the session replacement"
    );
    assert_no_call_ended_before_connected(&call_state_snapshot(&call_states_a), "alice");
    assert_no_call_ended_before_connected(&call_state_snapshot(&call_states_b), "bob");

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// Recreates `test_session_simultaneous_dial_then_call[iter-3-clean]` (CI run
/// 46290125181, sweep 0). Bob accepted Alice's call on the listener session in
/// the same instant his own dial replaced it. The accepted negotiation died with
/// the replaced session, Alice re-drove her still-pending call on the winning
/// session, and Bob was prompted a second time for a call he had already
/// accepted.
///
/// Deterministic ordering: Bob's accepted negotiation is parked in `setup_call`
/// (gated `input_sample_rate`) while his dial completes, so the replacement lands
/// between Bob's answer and his HelloAck, and Alice's re-driven Hello reaches the
/// winning session before the replaced negotiation can resume.
#[tokio::test(flavor = "multi_thread")]
async fn accept_on_session_replaced_by_own_dial_answers_redriven_call() {
    accept_on_replaced_session_answers_redriven_call(true).await;
}

/// Mirror of `accept_on_session_replaced_by_own_dial_answers_redriven_call` from CI
/// run 46298150942 (sweep 0): Alice's own dial won the glare, so Bob's answering
/// session was replaced by the caller's dial rather than his own, and Alice
/// re-drove her still-pending call on it.
#[tokio::test(flavor = "multi_thread")]
async fn accept_on_session_replaced_by_caller_dial_answers_redriven_call() {
    accept_on_replaced_session_answers_redriven_call(false).await;
}

/// Bob accepts Alice's call on the session that carried her Hello, and a dial still
/// in flight from the collision winner (Bob when `callee_dial_wins`, otherwise
/// Alice) replaces that session before Bob's HelloAck goes out.
async fn accept_on_replaced_session_answers_redriven_call(callee_dial_wins: bool) {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    // The peer that sorts first wins the glare with its outbound (client) dial
    // on both sides.
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if (key_b.public() < key_a.public()) == callee_dial_wins {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new("Amélie Dubois".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("Björn Åström".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_b = PendingAcceptProbe::default();

    let device_probe_b = DeviceSelectionProbe::default();
    let input_gate_b = InputSampleRateGate::default();
    let host_b = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
        .with_device_selection_probe(device_probe_b.clone())
        .with_input_sample_rate_gate(input_gate_b.clone());
    let input_rate_reads = || {
        device_probe_b
            .snapshot()
            .iter()
            .filter(|(operation, _)| *operation == DeviceSelectionOperation::InputSampleRate)
            .count()
    };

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
        host_b,
        call_states_b.clone(),
        accept_probe_b.clone(),
    )
    .await;
    client_b
        .telepathy
        .set_input_device(Some(MOCK_DEVICE_ID.to_string()))
        .await;

    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    // The winner's dial stays in flight while the loser's dial installs the
    // session that carries Alice's Hello and opens Bob's prompt.
    if callee_dial_wins {
        client_b.session_status_probe.park_connecting();
        client_b.telepathy.start_session(&contact_a).await;
        client_b
            .session_status_probe
            .wait_for(peer_a.as_bytes(), SessionStatus::Connecting)
            .await;
        client_a.telepathy.start_session(&contact_b).await;
    } else {
        client_a.session_status_probe.park_connecting();
        client_a.telepathy.start_session(&contact_b).await;
        client_a
            .session_status_probe
            .wait_for(peer_b.as_bytes(), SessionStatus::Connecting)
            .await;
        client_b.telepathy.start_session(&contact_a).await;
    }
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");
    accept_probe_b.wait_opened().await;

    // Bob answers; the accepted negotiation parks in setup_call before HelloAck.
    let reads_before_answer = input_rate_reads();
    accept_probe_b.accept();
    device_probe_b
        .wait_for(
            DeviceSelectionOperation::InputSampleRate,
            MOCK_DEVICE_ID,
            reads_before_answer + 1,
        )
        .await;

    // The winner's dial now completes and replaces the answering session, and
    // Alice re-drives her pending call on the winning session.
    if callee_dial_wins {
        client_b.session_status_probe.release_connecting();
    } else {
        client_a.session_status_probe.release_connecting();
    }

    // The re-driven Hello reached Bob's winning session once it either raised a
    // second prompt or answered it from Bob's earlier accept.
    let peer_a_id = peer_a.to_string();
    let answered =
        || !log_lines_containing(&["accepted_answer_transferred", &peer_a_id]).is_empty();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while accept_probe_b.opened.load(Relaxed) < 2 && !answered() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "alice's re-driven call never reached bob's winning session"
        );
        sleep(Duration::from_millis(25)).await;
    }
    let prompts = accept_probe_b.opened.load(Relaxed);
    input_gate_b.release();
    assert_eq!(
        prompts, 1,
        "bob already accepted this call; the re-driven offer must not prompt him again"
    );

    wait_for_connected(&call_states_a, "alice re-driven call").await;
    wait_for_connected(&call_states_b, "bob answered call").await;
    assert_no_call_ended_before_connected(&call_state_snapshot(&call_states_a), "alice");
    assert_no_call_ended_before_connected(&call_state_snapshot(&call_states_b), "bob");

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// A peer that has a dial in flight that will win the glare must not commit a call
/// to the session that dial is about to replace. Otherwise the callee's HelloAck
/// can start the call on the losing session, which then ends with it, and nothing
/// re-drives the offer. Covers both sides: Alice acting on a HelloAck while her own
/// winning dial connects, and Bob sending one while his does.
#[tokio::test(flavor = "multi_thread")]
async fn caller_holds_hello_ack_while_its_winning_dial_connects() {
    call_waits_for_winning_dial(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn callee_holds_hello_ack_while_its_winning_dial_connects() {
    call_waits_for_winning_dial(false).await;
}

async fn call_waits_for_winning_dial(caller_dial_wins: bool) {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    // The peer that sorts first wins the glare with its outbound dial.
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if (key_a.public() < key_b.public()) == caller_dial_wins {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new("Ngozi Okafor".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("Søren Kierkegård".to_string(), key_b.public().to_string())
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

    // The winner's dial stays in flight while the loser's dial carries the call.
    if caller_dial_wins {
        client_a.session_status_probe.park_connecting();
        client_a.telepathy.start_session(&contact_b).await;
        client_a
            .session_status_probe
            .wait_for(peer_b.as_bytes(), SessionStatus::Connecting)
            .await;
        client_b.telepathy.start_session(&contact_a).await;
    } else {
        client_b.session_status_probe.park_connecting();
        client_b.telepathy.start_session(&contact_a).await;
        client_b
            .session_status_probe
            .wait_for(peer_a.as_bytes(), SessionStatus::Connecting)
            .await;
        client_a.telepathy.start_session(&contact_b).await;
    }
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");
    accept_probe_b.wait_opened().await;
    accept_probe_b.accept();
    accept_probe_b.wait_accepted().await;

    // In-process, an answer committed to the losing session connects within
    // milliseconds; give it ample time to show up.
    sleep(Duration::from_millis(750)).await;
    let alice_early = call_state_snapshot(&call_states_a);
    let bob_early = call_state_snapshot(&call_states_b);
    let caller_started_on_loser = alice_early
        .iter()
        .any(|state| matches!(state, CallState::Connected));
    let callee_started_on_loser = !caller_dial_wins
        && bob_early
            .iter()
            .any(|state| matches!(state, CallState::Connected));

    if caller_dial_wins {
        client_a.session_status_probe.release_connecting();
    } else {
        client_b.session_status_probe.release_connecting();
    }
    assert!(
        !caller_started_on_loser && !callee_started_on_loser,
        "the call must not start on the session the winning dial replaces; \
         alice={alice_early:?} bob={bob_early:?}"
    );

    wait_for_last_state_connected(&call_states_a, "alice").await;
    wait_for_last_state_connected(&call_states_b, "bob").await;
    let alice_states = call_state_snapshot(&call_states_a);
    assert!(
        !alice_states
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(..))),
        "alice's call must survive the glare: {alice_states:?}"
    );
    assert_eq!(
        accept_probe_b.opened.load(Relaxed),
        1,
        "bob accepted once; the re-driven offer must not prompt him again"
    );

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// Waits until `call_states` ends in `Connected`, i.e. the latest call is live.
async fn wait_for_last_state_connected(call_states: &Arc<Mutex<Vec<CallState>>>, label: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let states = call_state_snapshot(call_states);
        if matches!(states.last(), Some(CallState::Connected)) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{label}'s latest call never connected: {states:?}"
        );
        sleep(Duration::from_millis(50)).await;
    }
}

/// Alice's own dial wins the glare after Bob accepted on the losing session, so
/// Bob's accepted call on that session still holds his call slot when Alice's
/// re-driven offer reaches his winning session. Bob must wait for that call to end
/// with its session instead of answering Busy, then apply his earlier answer.
///
/// Deterministic ordering: Bob's accepted call is parked opening its output device
/// (gated `open_output`), so it holds the slot until the re-driven offer is
/// waiting on it.
#[tokio::test(flavor = "multi_thread")]
async fn redriven_call_waits_for_superseded_accepted_call_instead_of_busy() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    // Alice sorts first, so her outbound dial wins the glare on both sides.
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() < key_b.public() {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new("Mei-Ling Chen".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("Tomás Ó Briain".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_b = PendingAcceptProbe::default();

    let device_probe_b = DeviceSelectionProbe::default();
    let output_gate_b = OutputOpenGate::default();
    let host_b = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
        .with_device_selection_probe(device_probe_b.clone())
        .with_output_open_gate(output_gate_b.clone());
    let output_opens = || {
        device_probe_b
            .snapshot()
            .iter()
            .filter(|(operation, _)| *operation == DeviceSelectionOperation::OpenOutput)
            .count()
    };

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
        host_b,
        call_states_b.clone(),
        accept_probe_b.clone(),
    )
    .await;

    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    // Alice's winning dial stays in flight while Bob's dial carries her call.
    client_a.session_status_probe.park_connecting();
    client_a.telepathy.start_session(&contact_b).await;
    client_a
        .session_status_probe
        .wait_for(peer_b.as_bytes(), SessionStatus::Connecting)
        .await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");
    accept_probe_b.wait_opened().await;
    let opens_before_answer = output_opens();
    accept_probe_b.accept();

    // Bob's accepted call on the losing session now holds his slot while it opens
    // its output, and Alice holds his HelloAck for her in-flight winning dial.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while output_opens() <= opens_before_answer {
        assert!(
            tokio::time::Instant::now() < deadline,
            "bob's accepted call never reached its output setup"
        );
        sleep(Duration::from_millis(25)).await;
    }

    // Alice's dial lands, replaces the losing session, and re-drives the offer.
    client_a.session_status_probe.release_connecting();
    let peer_a_id = peer_a.to_string();
    let waiting = || {
        !log_lines_containing(&["incoming_call_waiting_for_superseded_call", &peer_a_id]).is_empty()
    };
    let alice_ended = || {
        call_state_snapshot(&call_states_a)
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(..)))
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !waiting() && !alice_ended() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "alice's re-driven offer never reached bob's winning session"
        );
        sleep(Duration::from_millis(25)).await;
    }
    output_gate_b.release();
    let alice_states = call_state_snapshot(&call_states_a);
    assert!(
        !alice_ended(),
        "bob must not answer the re-driven offer with Busy while his superseded call ends: {alice_states:?}"
    );

    wait_for_last_state_connected(&call_states_a, "alice").await;
    wait_for_last_state_connected(&call_states_b, "bob").await;
    assert_eq!(
        accept_probe_b.opened.load(Relaxed),
        1,
        "bob accepted once; the re-driven offer must not prompt him again"
    );

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// Alice's own dial wins the glare after Bob accepted and connected on the losing
/// session, and Bob's side installs that dial first: his connected call ends with
/// the replaced session before Alice's `SessionReplaced` goodbye can arrive, so the
/// re-driven offer reaches Bob with nothing on his side saying the old call was
/// superseded. Bob must still recognize the same offer and answer it.
///
/// Deterministic ordering: Alice's contact lookup for her own landing dial is
/// parked, which holds her side of the collision (and her goodbye) until Bob's
/// side has replaced the session and ended the call.
#[tokio::test(flavor = "multi_thread")]
async fn redriven_offer_reaches_callee_before_callers_goodbye() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    // Alice sorts first, so her outbound dial wins the glare on both sides.
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() < key_b.public() {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new("Aiyana Redcloud".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("Lukas Müller-Weiß".to_string(), key_b.public().to_string())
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

    // Alice's winning dial stays in flight while Bob's dial carries her call.
    client_a.session_status_probe.park_connecting();
    client_a.telepathy.start_session(&contact_b).await;
    client_a
        .session_status_probe
        .wait_for(peer_b.as_bytes(), SessionStatus::Connecting)
        .await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    let losing_session_b = client_b
        .telepathy
        .inner
        .session_states
        .read()
        .await
        .get(&peer_a)
        .map(|state| state.id())
        .expect("bob should register the losing session");

    // Bob answers and connects on the losing session; Alice holds his HelloAck
    // for her in-flight winning dial.
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");
    accept_probe_b.wait_opened().await;
    accept_probe_b.accept();
    wait_for_connected(&call_states_b, "bob on the losing session").await;
    wait_for_log_line(
        &["hello_ack_held_for_winning_dial", &peer_b.to_string()],
        "alice holds bob's answer for her winning dial",
    )
    .await;

    // Alice's dial lands, but her side of the collision is held at its contact
    // lookup while Bob's side installs the dial and ends the call on the loser.
    client_a.contact_lookup_probe.park_next(peer_b.as_bytes());
    client_a.session_status_probe.release_connecting();
    client_a.contact_lookup_probe.wait_parked().await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let current = client_b
            .telepathy
            .inner
            .session_states
            .read()
            .await
            .get(&peer_a)
            .map(|state| state.id());
        let slot = client_b
            .telepathy
            .inner
            .core_state
            .call_slot
            .snapshot()
            .expect("bob's call slot snapshot should succeed");
        if current.is_some_and(|id| id != losing_session_b) && slot.state == CallSlotState::Idle {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "bob's side never replaced the losing session and ended its call"
        );
        sleep(Duration::from_millis(25)).await;
    }
    // Bob's call ended with its session, not on a goodbye from Alice.
    let bob_before_redrive = call_state_snapshot(&call_states_b);
    assert!(
        matches!(bob_before_redrive.as_slice(), [CallState::Connected]),
        "bob's call on the losing session must end silently with that session: {bob_before_redrive:?}"
    );

    // Alice's side now resolves the collision and re-drives the offer.
    client_a.contact_lookup_probe.release_parked();
    wait_for_last_state_connected(&call_states_a, "alice").await;
    wait_for_last_state_connected(&call_states_b, "bob").await;
    let alice_states = call_state_snapshot(&call_states_a);
    assert!(
        !alice_states
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(..))),
        "alice's call must survive the glare: {alice_states:?}"
    );
    assert_eq!(
        accept_probe_b.opened.load(Relaxed),
        1,
        "bob accepted once; the re-driven offer must not prompt him again"
    );

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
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

/// Shared glare geometry for parked-prompt tests: Bob's outbound dial is parked
/// at Connecting while Alice's dial installs the listener session on Bob and her
/// Hello opens Bob's accept prompt on it. Returns once the prompt is open.
async fn setup_parked_prompt_glare(
    relay_map: &iroh::RelayMap,
    codec_config: &CodecConfig,
) -> (
    ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    Contact,
    Contact,
    PendingAcceptProbe,
    Arc<Mutex<Vec<CallState>>>,
) {
    // Bob sorts before Alice so Bob's outbound (client) connection wins the
    // collision on Bob via `should_keep_new_session`.
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_b.public() < key_a.public() {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new(
        "parked-prompt-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "parked-prompt-client-b".to_string(),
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
        codec_config,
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
        codec_config,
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

    client_b.session_status_probe.park_connecting();
    client_b.telepathy.start_session(&contact_a).await;
    client_b
        .session_status_probe
        .wait_for(
            contact_a.get_peer_id().as_bytes(),
            SessionStatus::Connecting,
        )
        .await;

    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");
    accept_probe_b.wait_opened().await;

    (
        client_a,
        client_b,
        contact_a,
        contact_b,
        accept_probe_b,
        call_states_a,
    )
}

/// Polls Bob's session map until his listener session is replaced, which is the
/// point where his accept prompt parked in the transfer registry.
async fn wait_for_prompt_parked<H>(
    client_b: &ClientHarness<H>,
    peer_a: &PublicKey,
    listener_id: Uuid,
) where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let replaced = async {
        loop {
            let current = client_b
                .telepathy
                .inner
                .session_states
                .read()
                .await
                .get(peer_a)
                .map(|state| state.id());
            if current != Some(listener_id) {
                return;
            }
            sleep(Duration::from_millis(25)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(60), replaced)
        .await
        .unwrap_or_else(|_| panic!("bob's listener session should be replaced by his dial"));
}

/// Recreates `test_caller_cancel_during_glare_then_room` from
/// `core-concurrency-races-pass-02` (#91): Alice hangs up while Bob's winning
/// dial is still held on her side, so her call ends before the replacement
/// session exists and no live stream carries her goodbye. Bob's parked prompt
/// must still be withdrawn promptly, well inside the offer window it would
/// otherwise wait out, and both peers must then join the room straight away
/// without a second prompt.
#[tokio::test(flavor = "multi_thread")]
async fn caller_cancel_during_glare_allows_immediate_room_join_without_second_prompt() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let (client_a, client_b, contact_a, contact_b, accept_probe_b, call_states_a) =
        setup_parked_prompt_glare(relay_map, &codec_config).await;
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    let listener_id = client_b
        .telepathy
        .inner
        .session_states
        .read()
        .await
        .get(&peer_a)
        .map(|state| state.id())
        .expect("bob should register the listener session");
    // Hold Bob's winning dial on Alice's side right after its handshake, so
    // Alice's replacement session cannot install before she hangs up.
    client_a.contact_lookup_probe.park_next(peer_b.as_bytes());
    client_b.session_status_probe.release_connecting();
    client_a.contact_lookup_probe.wait_parked().await;
    wait_for_prompt_parked(&client_b, &peer_a, listener_id).await;

    client_a.telepathy.end_call().await;
    client_a.contact_lookup_probe.release_parked();

    // The parked prompt expires on its own after the 10 s offer window; the
    // hang-up has to reach Bob well before that.
    tokio::time::timeout(Duration::from_secs(3), accept_probe_b.wait_cancelled())
        .await
        .expect("bob's parked prompt must be withdrawn when alice hangs up during glare");

    let room_members = common::sorted_room_members(&contact_a, &contact_b);
    let (join_a, join_b) = tokio::join!(
        client_a.telepathy.join_room(room_members.clone()),
        client_b.telepathy.join_room(room_members),
    );
    let states_a = call_state_snapshot(&call_states_a);
    let opened_prompts = accept_probe_b.opened.load(Relaxed);

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;

    join_a.expect("caller should immediately join the room after cancellation during glare");
    join_b.expect("callee should immediately join the room after cancellation during glare");
    assert_eq!(
        opened_prompts, 1,
        "collision cleanup must not re-drive the cancelled call into a second prompt"
    );
    assert_no_busy_end(&states_a, "caller after cancellation and room join");
}

/// The other #91 ordering, from System Tests Nightly run 46325584578: Alice
/// hangs up just as Bob's winning dial replaces the listener session carrying
/// her offer. Her plain goodbye still reaches that session and cancels the
/// prompt, but by the time it releases the pending slot the session has been
/// replaced. The hang-up must still release Bob's slot rather than keep it for
/// a re-drive that will never come, so the room join that follows the visible
/// cancellation succeeds.
#[tokio::test(flavor = "multi_thread")]
async fn caller_hang_up_racing_callee_glare_win_releases_callee_slot() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let (client_a, client_b, contact_a, contact_b, accept_probe_b, call_states_a) =
        setup_parked_prompt_glare(relay_map, &codec_config).await;
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    // Hold Bob's session map so his winning dial queues on it right after its
    // contact lookup, and hold that dial on Alice's side so her hang-up travels
    // on the old session.
    let bob_lookups = client_b.contact_lookup_probe.count(peer_a.as_bytes());
    client_a.contact_lookup_probe.park_next(peer_b.as_bytes());
    let bob_sessions = client_b.telepathy.inner.session_states.write().await;
    client_b.session_status_probe.release_connecting();
    client_b
        .contact_lookup_probe
        .wait_for(peer_a.as_bytes(), bob_lookups + 1)
        .await;
    client_a.contact_lookup_probe.wait_parked().await;

    // Alice's goodbye is written once end_call returns. Bob's old session
    // reads it as soon as it lands and queues its slot release behind the dial
    // on the fair lock, so the dial installs first and the release sees a
    // replaced session. Nothing on Bob's side is observable while that release
    // waits on the lock, so allow the local delivery a bounded moment. A late
    // delivery fails this test instead of passing it: the old session would
    // then stop first and park the prompt, which never shows as cancelled.
    client_a.telepathy.end_call().await;
    sleep(Duration::from_millis(500)).await;
    drop(bob_sessions);

    tokio::time::timeout(Duration::from_secs(3), accept_probe_b.wait_cancelled())
        .await
        .expect("bob's prompt must close promptly when alice hangs up during glare");

    // Bob joins the moment his prompt disappears, as a user would.
    let room_members = common::sorted_room_members(&contact_a, &contact_b);
    let join_b = client_b.telepathy.join_room(room_members.clone()).await;
    client_a.contact_lookup_probe.release_parked();
    let join_a = client_a.telepathy.join_room(room_members).await;
    let states_a = call_state_snapshot(&call_states_a);
    let opened_prompts = accept_probe_b.opened.load(Relaxed);

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;

    join_b.expect("bob's slot must be free once his prompt shows as cancelled");
    join_a.expect("alice should join the room after hanging up");
    assert_eq!(
        opened_prompts, 1,
        "the hang-up must not lead to a second prompt"
    );
    assert_no_busy_end(&states_a, "caller after hang-up and room join");
}

/// Manager reset must cancel a parked accept prompt and release its retained
/// pending generation: `reset_sessions` drains the transfer registry.
#[tokio::test(flavor = "multi_thread")]
async fn reset_sessions_cancels_parked_accept_prompt() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let (client_a, client_b, contact_a, _contact_b, accept_probe_b, _states_a) =
        setup_parked_prompt_glare(relay_map, &codec_config).await;
    let peer_a = contact_a.get_peer_id();

    // Hold Alice's session map so her collision handling cannot install the
    // replacement session: no re-driven Hello arrives and Bob's prompt stays parked.
    let alice_session_lock = client_a.telepathy.inner.session_states.write().await;
    let listener_id = client_b
        .telepathy
        .inner
        .session_states
        .read()
        .await
        .get(&peer_a)
        .map(|state| state.id())
        .expect("bob should register the listener session");

    client_b.session_status_probe.release_connecting();
    wait_for_prompt_parked(&client_b, &peer_a, listener_id).await;

    let shutdown_b = client_b.telepathy.shutdown();
    tokio::pin!(shutdown_b);
    tokio::join!(
        async {
            shutdown_b.await;
        },
        async {
            accept_probe_b.wait_cancelled().await;
        }
    );
    wait_for_slot_idle(
        &client_b,
        "reset must release the parked prompt's retained pending generation",
    )
    .await;

    assert_eq!(accept_probe_b.opened.load(Relaxed), 1);
    assert_eq!(accept_probe_b.cancelled.load(Relaxed), 1);
    assert_eq!(accept_probe_b.accepted.load(Relaxed), 0);

    drop(alice_session_lock);
    client_a.telepathy.shutdown().await;
}

/// A parked accept prompt whose caller hangs up before the replacement session
/// re-drives the Hello must not leak: it expires once the caller's offer window
/// elapses, cancelling the prompt and releasing the retained pending generation.
#[tokio::test(flavor = "multi_thread")]
async fn parked_accept_prompt_expires_when_caller_hangs_up_before_adoption() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let (client_a, client_b, contact_a, _contact_b, accept_probe_b, _states_a) =
        setup_parked_prompt_glare(relay_map, &codec_config).await;
    let peer_a = contact_a.get_peer_id();

    // Hold Alice's session map through the expiry window so her replacement
    // session cannot install and no re-driven Hello can adopt Bob's prompt.
    let alice_session_lock = client_a.telepathy.inner.session_states.write().await;
    let listener_id = client_b
        .telepathy
        .inner
        .session_states
        .read()
        .await
        .get(&peer_a)
        .map(|state| state.id())
        .expect("bob should register the listener session");

    client_b.session_status_probe.release_connecting();
    wait_for_prompt_parked(&client_b, &peer_a, listener_id).await;

    // Alice hangs up while her replacement is still blocked: Bob's prompt can
    // never be adopted and must expire on its own.
    let end_call_a = client_a.telepathy.end_call();
    tokio::pin!(end_call_a);

    accept_probe_b.wait_cancelled().await;
    assert_eq!(accept_probe_b.opened.load(Relaxed), 1);
    assert_eq!(accept_probe_b.accepted.load(Relaxed), 0);
    wait_for_slot_idle(&client_b, &peer_a.to_string()).await;

    drop(alice_session_lock);
    end_call_a.await;
    client_b.telepathy.shutdown().await;
    client_a.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn transferred_accept_prompt_timeout_cancels_without_reparking() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let (client_a, client_b, _contact_a, _contact_b, accept_probe_b, _states_a) =
        setup_parked_prompt_glare(relay_map, &codec_config).await;

    let alice_session_lock = client_a.telepathy.inner.session_states.write().await;
    let bob_session_lock = client_b.telepathy.inner.session_states.write().await;
    client_b.session_status_probe.release_connecting();
    sleep(Duration::from_millis(100)).await;
    sleep(Duration::from_secs(11)).await;
    drop(bob_session_lock);

    tokio::time::timeout(Duration::from_secs(5), accept_probe_b.wait_cancelled())
        .await
        .expect(
            "adopted prompt must cancel with its offer timeout, not a re-parked transfer timeout",
        );
    assert_eq!(accept_probe_b.opened.load(Relaxed), 1);
    assert_eq!(accept_probe_b.accepted.load(Relaxed), 0);

    drop(alice_session_lock);
    wait_for_slot_idle(
        &client_b,
        "adopted prompt expiry must release only its captured pending generation",
    )
    .await;

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// An accepted prompt whose session goes stale before the HelloAck is written
/// must abort instead of completing on a session the manager no longer owns:
/// the caller sees a fast session-stopped end (never the 10s HelloAck timeout),
/// both slots release, and a fresh call connects normally afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn accepted_prompt_on_stale_session_aborts_before_hello_ack() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new(
        "stale-accept-caller-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "stale-accept-callee-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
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
        .expect("alice should start the call");
    accept_probe_b.wait_opened().await;

    // The negotiation's session-currency check takes the session map read lock;
    // holding the write lock lets the test go stale deterministically between
    // the user's accept and the HelloAck write.
    let mut session_lock = client_b.telepathy.inner.session_states.write().await;
    accept_probe_b.accept();
    accept_probe_b.wait_accepted().await;
    // wait for the negotiation to reach the locked check
    sleep(Duration::from_millis(100)).await;
    let removed = session_lock.remove(&peer_a);
    assert!(removed.is_some(), "bob's session should be registered");
    drop(session_lock);

    wait_for_slot_idle(&client_b, &peer_a.to_string()).await;
    // The abort's session-stopped goodbye races the session teardown's connection
    // close: when the close wins, Alice terminalizes on her HelloAck timeout
    // instead. Either terminal state proves the stale session completed no call.
    {
        let wait = async {
            loop {
                let states = call_state_snapshot(&call_states_a);
                if states
                    .iter()
                    .any(|state| matches!(state, CallState::CallEnded(_, _)))
                {
                    return states;
                }
                assert!(
                    !states
                        .iter()
                        .any(|state| matches!(state, CallState::Connected)),
                    "alice must never connect on the stale session; states={states:?}"
                );
                sleep(Duration::from_millis(50)).await;
            }
        };
        let states = tokio::time::timeout(Duration::from_secs(60), wait)
            .await
            .unwrap_or_else(|_| panic!("alice should observe a terminal call state"));
        assert!(
            !states
                .iter()
                .any(|state| matches!(state, CallState::Connected)),
            "alice must never connect on the stale session; states={states:?}"
        );
    }
    assert_eq!(accept_probe_b.cancelled.load(Relaxed), 0);
    assert_eq!(accept_probe_b.accepted.load(Relaxed), 1);

    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start a fresh call");
    accept_probe_b.wait_opened_count(2).await;
    accept_probe_b.accept();
    wait_for_connected(&call_states_a, "alice recovery call").await;

    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// An unanswered incoming offer expires with the caller's own negotiation
/// timeout: the prompt is cancelled and the pending slot released instead of
/// waiting on user input forever.
#[tokio::test(flavor = "multi_thread")]
async fn unanswered_accept_prompt_expires_with_caller_offer_window() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new(
        "expiring-offer-caller-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "expiring-offer-callee-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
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
        .expect("alice should start the call");
    accept_probe_b.wait_opened().await;

    accept_probe_b.wait_cancelled().await;
    assert_eq!(accept_probe_b.opened.load(Relaxed), 1);
    assert_eq!(accept_probe_b.accepted.load(Relaxed), 0);
    assert_call_slot_idle(
        &client_b,
        "offer expiry must release the pending incoming slot",
    );
    wait_for_slot_idle(&client_a, &peer_a.to_string()).await;

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
