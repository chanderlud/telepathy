//! Race-hunt reproductions: protocol_transport scope (orchestrator).
//! See docs/findings/2026-12-01-core-race-hunt/protocol_transport.md

use super::common::{
    ClientHarness, ContactLookupProbe, DEFAULT_SAMPLE_RATE, ManagerLifecycle, MockTelepathyHandle,
    SessionStatusProbe, build_client_with_lookup_contacts, construct_mock_callbacks,
    init_test_tracing, shared_address_lookup, shared_relay_map, wait_for_connected,
    wait_for_sessions,
};
use iroh::SecretKey;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::overlay::Overlay;
use telepathy_core::types::{CallState, CodecConfig, NetworkConfig, ScreenshareConfig};
use telepathy_core::types::{ChatMessage, Contact};
use tokio::sync::{Notify, Semaphore, mpsc};

/// Capacity of the per-session chat channel (`TelepathyCore::initialize_session`).
const SESSION_CHAT_CHANNEL_CAPACITY: usize = 8;

/// User-facing text of `ErrorKind::NoActiveCall`, which reaches Flutter as
/// `DartError.message` and the CLI as the `AckErr` text.
const NO_ACTIVE_CALL: &str = "No active call with this contact";

/// Bound on any single `send_chat` that must not wait on a call controller.
const SEND_CHAT_BOUND: Duration = Duration::from_secs(5);

/// protocol_transport-1: `send_chat` used to await the session's bounded (8)
/// `message_channel` with no active-call gate. Only `call_controller` drains
/// that channel, so with a connected session and no call the first eight
/// messages queued silently and the ninth blocked forever.
///
/// Interleaving forced: A establishes a session to B (no call is ever placed),
/// then calls `send_chat` one more time than the channel holds.
///
/// Contract: every send returns promptly with `NoActiveCall`; none is queued.
/// Before the fix the first eight returned `Ok` and the ninth never returned.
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

    let mut outcomes = Vec::new();
    for i in 0..=SESSION_CHAT_CHANNEL_CAPACITY {
        let mut message = client_a.telepathy.build_chat(
            &contact_b,
            format!("Grüße #{i} — sent with no call ✉"),
            vec![],
        );
        let outcome =
            tokio::time::timeout(SEND_CHAT_BOUND, client_a.telepathy.send_chat(&mut message))
                .await
                .map(|result| result.map_err(|error| error.to_string()));
        outcomes.push(outcome);
    }

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;

    for (i, outcome) in outcomes.into_iter().enumerate() {
        let result = outcome.unwrap_or_else(|_| {
            panic!(
                "BUG protocol_transport-1: send_chat #{i} blocked with a connected session and no \
                 active call; the bounded session chat channel (capacity \
                 {SESSION_CHAT_CHANNEL_CAPACITY}) is only drained by call_controller"
            )
        });
        assert_eq!(
            result,
            Err(NO_ACTIVE_CALL.to_string()),
            "BUG protocol_transport-1: send_chat #{i} without an active call must be rejected \
             instead of being queued for a later call"
        );
    }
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

type ChatCallbackFuture = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Client whose `message_received` callback is `on_message`.
async fn build_chat_client(
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    call_states: Arc<Mutex<Vec<CallState>>>,
    on_message: impl FnMut(ChatMessage) -> ChatCallbackFuture + Send + 'static,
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
        .returning(on_message);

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

/// Client whose `message_received` callback records chat text into `probe`.
async fn build_chat_probed_client(
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    call_states: Arc<Mutex<Vec<CallState>>>,
    probe: ChatProbe,
) -> ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>> {
    build_chat_client(
        identity,
        contacts,
        codec_config,
        call_states,
        move |message: ChatMessage| -> ChatCallbackFuture {
            probe.record(message.text.clone());
            Box::pin(async {})
        },
    )
    .await
}

/// protocol_transport-2: chat sent while no call was active used to be
/// accepted, parked in the session's bounded `message_channel`, and flushed to
/// the peer by the next call's `call_controller`, so a message typed outside any
/// call surfaced inside a later, unrelated call (stamped with the new call's time).
///
/// Interleaving forced: A establishes a session to B and `send_chat`s once with
/// no call active. A then calls B (B auto-accepts) and sends one message inside
/// the call.
///
/// Contract: the pre-call send is rejected with `NoActiveCall`, the in-call send
/// is accepted, and B receives exactly the in-call message. Before the fix B
/// received the pre-call text first.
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
    let stale_result =
        tokio::time::timeout(SEND_CHAT_BOUND, client_a.telepathy.send_chat(&mut stale))
            .await
            .expect("a send_chat without a call must return promptly")
            .map_err(|error| error.to_string());
    assert_eq!(
        stale_result,
        Err(NO_ACTIVE_CALL.to_string()),
        "BUG protocol_transport-2: chat sent with no active call must be rejected, not queued \
         for the next call"
    );
    assert_eq!(
        chat_probe_b.len(),
        0,
        "nothing is delivered while no call controller runs"
    );

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("client a starts a call after the queued chat");
    wait_for_connected(&call_states_a, "stale-chat client_a").await;
    wait_for_connected(&call_states_b, "stale-chat client_b").await;

    let live_text = "Typed during the call — ça marche ✓";
    let mut live = client_a
        .telepathy
        .build_chat(&contact_b, live_text.to_string(), vec![]);
    tokio::time::timeout(SEND_CHAT_BOUND, client_a.telepathy.send_chat(&mut live))
        .await
        .expect("send_chat inside an active call must return promptly")
        .expect("chat inside an active call is accepted");
    // The session channel is FIFO, so a flushed stale message would arrive first.
    let delivered = chat_probe_b.wait_for_count(1).await;

    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;

    assert!(delivered, "the in-call chat must reach B");
    assert_eq!(
        chat_probe_b.snapshot(),
        vec![live_text.to_string()],
        "BUG protocol_transport-2: B must receive only the chat sent during this call; chat \
         queued outside a call must not be flushed into a later call"
    );
}

/// protocol_transport-2, hang-up variant: chat that `send_chat` accepted while a
/// call was live, but that the call's controller had not written when the call
/// ended, must not be flushed into the next call on the same session; a send
/// still waiting for channel capacity must fail when the call ends.
///
/// Interleaving forced: A calls B. B sends A a chat and A's `message_received`
/// callback parks, holding A's call controller inside its read arm. While it is
/// parked A fills the session chat channel (eight accepted sends) and starts a
/// ninth that waits for capacity. A hangs up: `end_call` notifies the controller
/// and returns after its bounded slot-release wait because the controller is
/// still parked. Releasing the callback lets the controller take the hang-up arm,
/// which is biased ahead of the chat arm, so it exits with all eight messages
/// unread. A then calls B again on the same session and sends one message.
///
/// Contract: the ninth send fails with `NoActiveCall` once the first call ends,
/// and B receives only the message sent during the second call. Without the
/// controller-start drain B received the eight stale messages first; without the
/// call-end check the ninth send stayed blocked into the second call.
#[tokio::test(flavor = "multi_thread")]
async fn race_protocol_transport_chat_queued_at_hang_up_is_not_flushed_into_the_next_call() {
    init_test_tracing();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("Ana Lucía Ferreira".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("Bjørn Ødegård".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let (entered_sender, mut entered) = mpsc::unbounded_channel::<String>();
    let release_a = Arc::new(Semaphore::new(0));
    let client_a = build_chat_client(
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        call_states_a.clone(),
        {
            let release_a = Arc::clone(&release_a);
            move |message: ChatMessage| -> ChatCallbackFuture {
                let _ = entered_sender.send(message.text.clone());
                let release = Arc::clone(&release_a);
                Box::pin(async move {
                    // Holds A's call controller in its read arm until released.
                    let _permit = release.acquire().await;
                })
            }
        },
    )
    .await;
    let chat_probe_b = ChatProbe::default();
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

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("client a starts the first call");
    wait_for_connected(&call_states_a, "hang-up-chat client_a").await;
    wait_for_connected(&call_states_b, "hang-up-chat client_b").await;
    let first_owner_a = client_a
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("snapshot a");
    let first_owner_b = client_b
        .telepathy
        .inner
        .core_state
        .call_slot
        .snapshot()
        .expect("snapshot b");

    let parking_text = "Can you hear me? 🎧";
    let mut from_b = client_b
        .telepathy
        .build_chat(&contact_a, parking_text.to_string(), vec![]);
    tokio::time::timeout(SEND_CHAT_BOUND, client_b.telepathy.send_chat(&mut from_b))
        .await
        .expect("b's send_chat returns promptly")
        .expect("b is in the call");
    let parked = tokio::time::timeout(Duration::from_secs(10), entered.recv())
        .await
        .expect("a's message_received callback is invoked")
        .expect("callback channel open");
    assert_eq!(parked, parking_text);

    for i in 0..SESSION_CHAT_CHANNEL_CAPACITY {
        let mut message = client_a.telepathy.build_chat(
            &contact_b,
            format!("Typed just before hanging up #{i}"),
            vec![],
        );
        tokio::time::timeout(SEND_CHAT_BOUND, client_a.telepathy.send_chat(&mut message))
            .await
            .unwrap_or_else(|_| panic!("send_chat #{i} blocked while the channel had capacity"))
            .expect("chat is accepted while the call is live");
    }

    let mut ninth = client_a.telepathy.build_chat(
        &contact_b,
        "Ninth message, waiting for capacity".to_string(),
        vec![],
    );
    let ninth_send = client_a.telepathy.send_chat(&mut ninth);
    tokio::pin!(ninth_send);
    // end_call notifies the parked controller, then gives up waiting for the
    // slot after its bounded timeout because the controller cannot run yet.
    let ninth_before_hang_up = tokio::select! {
        biased;
        result = &mut ninth_send => Some(result.map_err(|error| error.to_string())),
        () = client_a.telepathy.end_call() => None,
    };
    assert_eq!(
        ninth_before_hang_up, None,
        "precondition: the ninth send waits for capacity while a's controller is parked"
    );

    release_a.add_permits(1);
    let ninth_result = tokio::time::timeout(SEND_CHAT_BOUND, &mut ninth_send)
        .await
        .map(|result| result.map_err(|error| error.to_string()));
    tokio::time::timeout(
        Duration::from_secs(10),
        client_a
            .telepathy
            .inner
            .core_state
            .call_slot
            .wait_for_release(first_owner_a),
    )
    .await
    .expect("a's first call releases its slot after the hang-up")
    .expect("a's slot release");
    tokio::time::timeout(
        Duration::from_secs(10),
        client_b
            .telepathy
            .inner
            .core_state
            .call_slot
            .wait_for_release(first_owner_b),
    )
    .await
    .expect("b's first call releases its slot after a's goodbye")
    .expect("b's slot release");
    assert_eq!(
        ninth_result,
        Ok(Err(NO_ACTIVE_CALL.to_string())),
        "BUG protocol_transport-2: a send waiting for capacity when the call ended must fail \
         (Err(Elapsed) here means it stayed blocked and would land in the next call)"
    );
    assert!(
        chat_probe_b.snapshot().is_empty(),
        "precondition: a's controller wrote nothing to b before the hang-up"
    );

    call_states_a.lock().unwrap().clear();
    call_states_b.lock().unwrap().clear();
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("client a starts the second call on the same session");
    wait_for_connected(&call_states_a, "hang-up-chat second call client_a").await;
    wait_for_connected(&call_states_b, "hang-up-chat second call client_b").await;

    let second_text = "Second call — fresh message ✓";
    let mut second = client_a
        .telepathy
        .build_chat(&contact_b, second_text.to_string(), vec![]);
    tokio::time::timeout(SEND_CHAT_BOUND, client_a.telepathy.send_chat(&mut second))
        .await
        .expect("send_chat in the second call returns promptly")
        .expect("chat in the second call is accepted");
    // FIFO channel: any flushed stale message would arrive before this one.
    let delivered = chat_probe_b.wait_for_count(1).await;

    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;

    assert!(delivered, "the second call's chat must reach b");
    assert_eq!(
        chat_probe_b.snapshot(),
        vec![second_text.to_string()],
        "BUG protocol_transport-2: chat queued before the first call ended was flushed into the \
         second call"
    );
}
