use super::wait_for_last_state_connected;
use crate::harness::{
    CallbackCapturingAudioHost, DEFAULT_SAMPLE_RATE, DeviceSelectionOperation,
    DeviceSelectionProbe, OutputOpenGate, PendingAcceptProbe, StreamErrorProbe,
    TwoClientShutdownGuard, build_client, build_client_with_accept_probe, call_state_snapshot,
    init_test_tracing, log_lines_containing, shared_relay_map, wait_for_connected,
    wait_for_log_line, wait_for_sessions,
};
use iroh::SecretKey;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};
use tokio::time::sleep;

/// Bob must wait for the superseded call to end with its session instead of answering
/// Busy. His microphone closes slowly, which keeps that call, and so his slot, until the
/// re-driven offer waits for it.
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
    let microphone_b = OutputOpenGate::default();
    let host_b = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
        .with_device_selection_probe(device_probe_b.clone())
        .with_input_close_gate(microphone_b.clone());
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

    // Bob's accepted call on the losing session holds his slot once it has opened its
    // devices, and Alice holds his HelloAck for her in-flight winning dial.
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
    microphone_b.release();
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

/// Bob had already connected on the losing session. He must recognize the re-driven offer
/// and answer it without prompting again.
#[tokio::test(flavor = "multi_thread")]
async fn redriven_offer_reconnects_a_callee_that_already_accepted() {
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
        .session_id(&peer_a)
        .await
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

    client_a.session_status_probe.release_connecting();
    // Bob is connected once already, so wait for the winner before the final state.
    let replaced = async {
        loop {
            let current = client_b.telepathy.session_id(&peer_a).await;
            if current.is_some_and(|id| id != losing_session_b) {
                return;
            }
            sleep(Duration::from_millis(25)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), replaced)
        .await
        .expect("alice's dial replaces the losing session on bob's side");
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
