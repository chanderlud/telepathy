//! Race-hunt reproductions: protocol_transport scope (orchestrator).
//! See docs/findings/2026-12-01-core-race-hunt/protocol_transport.md

use super::common::{
    ClientHarness, ContactLookupProbe, DEFAULT_SAMPLE_RATE, ManagerLifecycle, MockTelepathyHandle,
    SessionStatusProbe, build_client_with_lookup_contacts, construct_mock_callbacks,
    init_test_tracing, shared_address_lookup, shared_relay_map, wait_for_connected,
    wait_for_sessions,
};
use iroh::SecretKey;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::overlay::Overlay;
use telepathy_core::types::Contact;
use telepathy_core::types::{CallState, CodecConfig, NetworkConfig, ScreenshareConfig};
use tokio::sync::Notify;

/// Capacity of the per-session chat channel (`TelepathyCore::initialize_session`).
const SESSION_CHAT_CHANNEL_CAPACITY: usize = 8;

/// protocol_transport-1: `send_chat` has no active-call gate and awaits the
/// session's bounded (8) `message_channel`. Only `call_controller` drains that
/// channel, so with a connected session and no call the first eight messages
/// queue silently and the ninth blocks forever.
///
/// Interleaving forced: A establishes a session to B (no call is ever placed),
/// then calls `send_chat` nine times.
///
/// Fails on current code: the ninth `send_chat` never returns (5s timeout),
/// even though the session is still connected and the caller holds no way to
/// unblock it short of placing a call.
///
/// Fix direction: gate `send_chat` on an active call for the peer (return
/// `ErrorKind::NoActiveCall` or drop like the no-session path) and/or drain
/// stale messages when a call controller starts.
#[tokio::test(flavor = "multi_thread")]
async fn race_protocol_transport_send_chat_blocks_forever_without_active_call() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("chat-client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("chat-client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let client_a = build_client_with_lookup_contacts(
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
    let client_b = build_client_with_lookup_contacts(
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
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    // Precondition: no call was ever placed, so no `call_controller` exists to
    // drain the session's chat channel.
    assert!(
        call_states_a.lock().unwrap().is_empty(),
        "precondition: client a never entered a call"
    );

    let per_send = Duration::from_secs(5);
    for i in 0..SESSION_CHAT_CHANNEL_CAPACITY {
        let mut message = client_a
            .telepathy
            .build_chat(&contact_b, format!("queued-{i}"), vec![]);
        tokio::time::timeout(per_send, client_a.telepathy.send_chat(&mut message))
            .await
            .unwrap_or_else(|_| panic!("BUG protocol_transport-1: send_chat #{i} blocked"))
            .expect("queued send_chat returns Ok while the channel has capacity");
    }

    let mut ninth = client_a
        .telepathy
        .build_chat(&contact_b, "ninth".to_string(), vec![]);
    let ninth_result =
        tokio::time::timeout(per_send, client_a.telepathy.send_chat(&mut ninth)).await;

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;

    assert!(
        ninth_result.is_ok(),
        "BUG protocol_transport-1: send_chat blocked forever with a connected session and no \
         active call; the bounded session chat channel (capacity {SESSION_CHAT_CHANNEL_CAPACITY}) \
         is full and only call_controller drains it"
    );
}

#[derive(Clone, Default)]
struct ChatProbe {
    texts: Arc<Mutex<Vec<String>>>,
    changed: Arc<Notify>,
}

impl ChatProbe {
    fn record(&self, text: String) {
        self.texts.lock().unwrap().push(text);
        self.changed.notify_waiters();
    }

    fn len(&self) -> usize {
        self.texts.lock().unwrap().len()
    }

    fn snapshot(&self) -> Vec<String> {
        self.texts.lock().unwrap().clone()
    }

    /// Waits (bounded) until at least `expected` chat messages arrived.
    async fn wait_for_count(&self, expected: usize) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.len() >= expected {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return self.len() >= expected;
            }
        }
    }
}

/// Client whose `message_received` callback records chat text into `probe`.
async fn build_chat_probed_client(
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    call_states: Arc<Mutex<Vec<CallState>>>,
    probe: ChatProbe,
) -> ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>> {
    let contact_lookup_probe = ContactLookupProbe::default();
    let session_status_probe = SessionStatusProbe::default();
    let is_active = Arc::new(AtomicBool::new(false));
    let is_relayed = Arc::new(AtomicBool::new(false));
    let mut mock = construct_mock_callbacks(
        contacts,
        is_active.clone(),
        is_relayed.clone(),
        call_states,
        None,
        ManagerLifecycle::Single,
        None,
        None,
        None,
        Some(session_status_probe.clone()),
    );
    mock.expect_message_received()
        .times(..)
        .returning(move |message| {
            probe.record(message.text.clone());
            Box::pin(async move {})
        });

    let network_config = NetworkConfig::mock(
        0,
        shared_relay_map(),
        None,
        None,
        None,
        Some(shared_address_lookup().clone()),
    );
    let overlay = Overlay::default();
    let screenshare = ScreenshareConfig::default();
    let host = MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    );
    let mut telepathy: MockTelepathyHandle<MockAudioHost<MockAudioInput, MockAudioOutput>> =
        TelepathyHandle::new(
            host,
            &network_config,
            &screenshare,
            &overlay,
            codec_config,
            mock,
        );
    *telepathy.inner.core_state.identity.write().await = Some(identity);
    telepathy.start_manager().await;
    telepathy.inner.core_state.manager_active.notified().await;

    ClientHarness {
        telepathy,
        is_active,
        contact_lookup_probe,
        session_status_probe,
    }
}

/// protocol_transport-2: chat sent while no call is active is not rejected; it
/// is parked in the session's bounded `message_channel` and flushed to the peer
/// by the next call's `call_controller`, so a message typed outside any call
/// surfaces inside a later, unrelated call (stamped with the new call's time).
///
/// Interleaving forced: A establishes a session to B and `send_chat`s once (no
/// call active, returns Ok). A then calls B; B auto-accepts.
///
/// Fails on current code: once both sides are Connected, B's `message_received`
/// fires with the text that was sent before the call began.
///
/// Fix direction: same gate as protocol_transport-1 (reject or drop chat when
/// the peer has no active call), and/or drain `message_channel` when a call
/// controller starts.
#[tokio::test(flavor = "multi_thread")]
async fn race_protocol_transport_stale_chat_is_flushed_on_the_next_call() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new(
        "stale-chat-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "stale-chat-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let chat_probe_b = ChatProbe::default();
    let client_a = build_client_with_lookup_contacts(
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
    let client_b = build_chat_probed_client(
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        call_states_b.clone(),
        chat_probe_b.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    // Precondition: no call has been placed on either side.
    assert!(
        call_states_a.lock().unwrap().is_empty() && call_states_b.lock().unwrap().is_empty(),
        "precondition: neither client has entered a call"
    );

    let mut stale =
        client_a
            .telepathy
            .build_chat(&contact_b, "typed-before-any-call".to_string(), vec![]);
    tokio::time::timeout(
        Duration::from_secs(5),
        client_a.telepathy.send_chat(&mut stale),
    )
    .await
    .expect("a single send_chat must return promptly")
    .expect("current code accepts chat without an active call");
    assert_eq!(
        chat_probe_b.len(),
        0,
        "precondition: nothing is delivered while no call controller runs"
    );

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("client a starts a call after the queued chat");
    wait_for_connected(&call_states_a, "stale-chat client_a").await;
    wait_for_connected(&call_states_b, "stale-chat client_b").await;

    // Positive convergence is done; give the transport a bounded window to
    // deliver anything the call start might flush.
    let flushed = chat_probe_b.wait_for_count(1).await;

    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;

    assert!(
        !flushed && chat_probe_b.snapshot().is_empty(),
        "BUG protocol_transport-2: B received {:?} during a call that started after the \
         message was sent; chat queued outside a call must not be flushed into a later call",
        chat_probe_b.snapshot()
    );
}
