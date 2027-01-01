//! See docs/findings/2026-12-01-core-race-hunt/protocol_transport.md

use super::{build_chat_client, build_chat_probed_client, texts};
use crate::harness::{
    DEFAULT_SAMPLE_RATE, EventLog, ScriptedFrame, ScriptedPeer, build_client, init_test_tracing,
    shared_relay_map, wait_for_connected, wait_for_initial_sessions, wait_for_log_line,
    wait_for_slot_idle,
};
use iroh::SecretKey;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CodecConfig, Contact};

/// Capacity of one call's chat queue (`call::port::CALL_CHAT_CAPACITY`).
const SESSION_CHAT_CHANNEL_CAPACITY: usize = 8;

/// User-facing text of `ErrorKind::NoActiveCall`.
const NO_ACTIVE_CALL: &str = "No active call with this contact";

const SEND_CHAT_BOUND: Duration = Duration::from_secs(5);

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
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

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
    let chat_probe_b = EventLog::default();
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
    let delivered = chat_probe_b.wait_for_len(1).await;

    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;

    assert!(delivered, "the in-call chat must reach B");
    assert_eq!(
        texts(&chat_probe_b),
        vec![live_text.to_string()],
        "BUG protocol_transport-2: B must receive only the chat sent during this call; chat \
         queued outside a call must not be flushed into a later call"
    );
}

/// B stops reading, so the large attachment stalls and the call's chat queue fills behind
/// it. What A's controller has not written at the hang-up must not reach the next call.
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
    let client_a = build_client(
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
    let first_owner_a = client_a.telepathy.call_slot().snapshot();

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
        client_a.telepathy.call_slot().snapshot(),
        first_owner_a,
        "a's first call releases its slot"
    );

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

/// API-03: the frontend drops a message of a call it no longer shows, so each message has to
/// name the call it arrived in.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_names_the_call_it_arrived_in() {
    init_test_tracing();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let (key_a, key_b) = (SecretKey::generate(), SecretKey::generate());
    let contact_a = Contact::new("Chloé Lefèvre".into(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Jürgen Groß".into(), key_b.public().to_string()).unwrap();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let received = EventLog::default();
    let recorder = received.clone();
    let client_a = build_chat_client(
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        call_states_a.clone(),
        move |message| {
            recorder.record((message.call_id, message.text.clone()));
            Box::pin(async {})
        },
    )
    .await;
    let client_b = build_chat_probed_client(
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        call_states_b.clone(),
        EventLog::default(),
    )
    .await;
    client_a.telepathy.start_session(&contact_b).await;
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    let mut expected = Vec::new();
    for text in ["Erster Anruf", "Zweiter Anruf"] {
        call_states_a.lock().unwrap().clear();
        call_states_b.lock().unwrap().clear();
        let call_id = client_a.telepathy.start_call(&contact_b).await.unwrap();
        let call_id = call_id.expect("nothing cancelled the start");
        wait_for_connected(&call_states_a, text).await;
        wait_for_connected(&call_states_b, text).await;
        let mut message = client_b
            .telepathy
            .build_chat(&contact_a, text.into(), Vec::new());
        client_b.telepathy.send_chat(&mut message).await.unwrap();
        expected.push((call_id, text.to_string()));
        assert!(received.wait_for_len(expected.len()).await);

        client_a.telepathy.end_call().await;
        let peer = contact_a.get_peer_id().to_string();
        wait_for_slot_idle(&client_a, &contact_b.get_peer_id().to_string()).await;
        wait_for_slot_idle(&client_b, &peer).await;
    }

    assert_eq!(received.snapshot(), expected);
    assert_ne!(expected[0].0, expected[1].0);
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
