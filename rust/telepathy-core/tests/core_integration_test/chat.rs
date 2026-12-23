//! Race-hunt reproductions: protocol_transport scope (orchestrator).
//! See docs/findings/2026-12-01-core-race-hunt/protocol_transport.md

use crate::common::{
    ClientHarness, ContactLookupProbe, DEFAULT_SAMPLE_RATE, ManagerLifecycle,
    RecordingTelepathyHandle, SessionStatusProbe, build_client_with_lookup_contacts,
    in_process_network_config, init_test_tracing, recording_callbacks, shared_relay_map,
    start_ready_manager, wait_for_connected, wait_for_initial_sessions, wait_for_log_line,
};
use crate::scripted_peer::{ScriptedFrame, ScriptedPeer};
use iroh::SecretKey;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::overlay::Overlay;
use telepathy_core::types::{CallState, CodecConfig, ScreenshareConfig};
use telepathy_core::types::{ChatMessage, Contact};
use tokio::sync::Notify;

/// Capacity of one call's chat queue (`call::port::CALL_CHAT_CAPACITY`).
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
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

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

/// The text and the named attachments of a received message.
type ReceivedChat = (String, Vec<(String, Vec<u8>)>);

#[derive(Clone, Default)]
struct ChatProbe {
    messages: Arc<Mutex<Vec<ReceivedChat>>>,
    changed: Arc<Notify>,
}

impl ChatProbe {
    fn record(&self, message: &ChatMessage) {
        self.messages
            .lock()
            .unwrap()
            .push((message.text.clone(), message.attachments()));
        self.changed.notify_waiters();
    }

    fn len(&self) -> usize {
        self.messages.lock().unwrap().len()
    }

    fn snapshot(&self) -> Vec<String> {
        let messages = self.messages.lock().unwrap();
        messages.iter().map(|(text, _)| text.clone()).collect()
    }

    fn attachments(&self) -> Vec<Vec<(String, Vec<u8>)>> {
        let messages = self.messages.lock().unwrap();
        messages
            .iter()
            .map(|(_, attachments)| attachments.clone())
            .collect()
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
    on_message: impl Fn(ChatMessage) -> ChatCallbackFuture + Send + Sync + 'static,
) -> ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>> {
    let contact_lookup_probe = ContactLookupProbe::default();
    let session_status_probe = SessionStatusProbe::default();
    let is_active = Arc::new(AtomicBool::new(false));
    let is_relayed = Arc::new(AtomicBool::new(false));
    let callbacks = recording_callbacks(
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
    )
    .with_message_received(on_message);

    let network_config = in_process_network_config(0, shared_relay_map());
    let overlay = Overlay::default();
    let screenshare = ScreenshareConfig::default();
    let host = MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    );
    let mut telepathy: RecordingTelepathyHandle<MockAudioHost<MockAudioInput, MockAudioOutput>> =
        TelepathyHandle::new(
            host,
            &network_config,
            &screenshare,
            &overlay,
            codec_config,
            callbacks,
        );
    start_ready_manager(&mut telepathy, &identity).await;

    ClientHarness {
        telepathy,
        is_active,
        contact_lookup_probe,
        session_status_probe,
    }
}

/// Client whose `message_received` callback records messages into `probe`.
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
            probe.record(&message);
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
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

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
/// Interleaving forced: B is a scripted peer that stops reading its control stream.
/// A calls B and B accepts. A sends a chat carrying a large attachment; B reads
/// nothing, so the attachment stalls once the stream's flow-control window is full,
/// as it would behind a stalled network. The controller hands over one chat at a
/// time, so A can fill the call's chat queue (eight accepted sends) and one more send
/// waits for capacity. A hangs up, which ends the call at once and drops the eight
/// messages. B then reads. A calls B again on the same session and sends one message.
///
/// Contract: the waiting send fails with `NoActiveCall` once the first call ends,
/// and B reads the large message, A's hang-up, and then only the message sent during
/// the second call.
#[tokio::test(flavor = "multi_thread")]
async fn race_protocol_transport_chat_queued_at_hang_up_is_not_flushed_into_the_next_call() {
    init_test_tracing();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let peer_a = key_a.public();
    let contact_b = Contact::new("Bjørn Ødegård".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let client_a = build_client_with_lookup_contacts(
        shared_relay_map(),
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
    let mut peer_b = ScriptedPeer::dial(shared_relay_map(), key_b, peer_a).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while client_a
        .telepathy
        .session_id(&contact_b.get_peer_id())
        .await
        .is_none()
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "a never admitted b's session"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("client a starts the first call");
    peer_b.accept_call().await;
    wait_for_connected(&call_states_a, "hang-up-chat client_a").await;
    let first_owner_a = client_a
        .telepathy
        .call_slot()
        .snapshot()
        .expect("snapshot a");

    // Larger than the stream's receive window, so it stalls while B is not reading.
    let large_text = "Holiday photos from Ålesund 📷";
    let mut large = client_a.telepathy.build_chat(
        &contact_b,
        large_text.to_string(),
        vec![("strand.raw".to_string(), vec![0x5a; 6 * 1024 * 1024])],
    );
    tokio::time::timeout(SEND_CHAT_BOUND, client_a.telepathy.send_chat(&mut large))
        .await
        .expect("the large send is queued promptly")
        .expect("a is in the call");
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
    // The controller logs each of these after it had a chance to take a queued chat.
    for unknown_offer in [0x6b0f_u64, 0x6b10] {
        peer_b.withdraw_unknown_offer(unknown_offer).await;
        wait_for_log_line(
            &[
                "call_controller_unexpected_message",
                &unknown_offer.to_string(),
            ],
            "a's controller keeps running while the large message waits",
        )
        .await;
    }

    let mut waiting = client_a.telepathy.build_chat(
        &contact_b,
        "One more, waiting for capacity".to_string(),
        vec![],
    );
    let (waiting_result, ()) = tokio::time::timeout(SEND_CHAT_BOUND, async {
        tokio::join!(
            client_a.telepathy.send_chat(&mut waiting),
            client_a.telepathy.end_call()
        )
    })
    .await
    .expect("the hang-up ends the call while b is not reading");
    assert_eq!(
        waiting_result.map_err(|error| error.to_string()),
        Err(NO_ACTIVE_CALL.to_string()),
        "BUG protocol_transport-2: a send waiting for capacity when the call ended must fail"
    );
    assert_ne!(
        client_a.telepathy.call_slot().snapshot().unwrap(),
        first_owner_a,
        "a's first call releases its slot"
    );

    // B reads again: the large message, then A's hang-up, and none of the queued chat.
    assert_eq!(
        peer_b.next_frame().await,
        ScriptedFrame::Chat(large_text.to_string()),
        "the large message was being written when a hung up"
    );
    assert_eq!(
        peer_b.next_frame().await,
        ScriptedFrame::Goodbye,
        "BUG protocol_transport-2: chat queued at the hang-up was written ahead of the goodbye"
    );

    call_states_a.lock().unwrap().clear();
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("client a starts the second call on the same session");
    peer_b.accept_call().await;
    wait_for_connected(&call_states_a, "hang-up-chat second call client_a").await;

    let second_text = "Second call — fresh message ✓";
    let mut second = client_a
        .telepathy
        .build_chat(&contact_b, second_text.to_string(), vec![]);
    tokio::time::timeout(SEND_CHAT_BOUND, client_a.telepathy.send_chat(&mut second))
        .await
        .expect("send_chat in the second call returns promptly")
        .expect("chat in the second call is accepted");
    // FIFO stream: any flushed stale message would arrive before this one.
    let delivered = peer_b.next_frame().await;

    client_a.telepathy.end_call().await;
    peer_b.close();
    client_a.telepathy.shutdown().await;

    assert_eq!(
        delivered,
        ScriptedFrame::Chat(second_text.to_string()),
        "BUG protocol_transport-2: chat queued before the first call ended was flushed into the \
         second call"
    );
}

/// Each side writes more than the other's flow-control window holds, so neither
/// attachment can arrive unless both sides keep reading while they write.
#[tokio::test(flavor = "multi_thread")]
async fn large_attachments_sent_at_the_same_time_both_arrive() {
    init_test_tracing();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("Rosa Park".to_string(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Marisol Ibáñez".to_string(), key_b.public().to_string()).unwrap();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let chat_probe_a = ChatProbe::default();
    let chat_probe_b = ChatProbe::default();
    let client_a = build_chat_probed_client(
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        call_states_a.clone(),
        chat_probe_a.clone(),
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
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    client_a.telepathy.start_call(&contact_b).await.unwrap();
    wait_for_connected(&call_states_a, "crossing attachments client_a").await;
    wait_for_connected(&call_states_b, "crossing attachments client_b").await;

    // Neither the direction nor a lost or repeated part can go unnoticed.
    let content = |seed: u32| -> Vec<u8> {
        (0..6 * 1024 * 1024 / 4)
            .flat_map(|index: u32| {
                index
                    .wrapping_mul(2_654_435_761)
                    .wrapping_add(seed)
                    .to_le_bytes()
            })
            .collect()
    };
    let coast = vec![("coast.raw".to_string(), content(1))];
    let garden = vec![("jardín.raw".to_string(), content(2))];
    let mut to_b = client_a.telepathy.build_chat(
        &contact_b,
        "Photos from the coast".to_string(),
        coast.clone(),
    );
    let mut to_a =
        client_b
            .telepathy
            .build_chat(&contact_a, "Fotos del jardín".to_string(), garden.clone());
    let (sent_by_a, sent_by_b) = tokio::join!(
        client_a.telepathy.send_chat(&mut to_b),
        client_b.telepathy.send_chat(&mut to_a)
    );
    sent_by_a.unwrap();
    sent_by_b.unwrap();
    let (arrived_at_a, arrived_at_b) = tokio::join!(
        chat_probe_a.wait_for_count(1),
        chat_probe_b.wait_for_count(1)
    );

    assert!(
        arrived_at_a && arrived_at_b,
        "both attachments must arrive: at a {arrived_at_a}, at b {arrived_at_b}"
    );
    // `assert_eq!` would print the megabytes.
    assert!(
        chat_probe_b.attachments() == [coast],
        "b gets a's file whole"
    );
    assert!(
        chat_probe_a.attachments() == [garden],
        "a gets b's file whole"
    );
    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
