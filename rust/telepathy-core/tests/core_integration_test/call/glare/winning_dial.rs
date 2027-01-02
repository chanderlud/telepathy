use super::wait_for_last_state_connected;
use crate::harness::{
    CallbackCapturingAudioHost, DEFAULT_SAMPLE_RATE, DeviceSelectionOperation,
    DeviceSelectionProbe, InputSampleRateGate, MOCK_DEVICE_ID, PendingAcceptProbe,
    StreamErrorProbe, TwoClientShutdownGuard, assert_no_call_ended_before_connected, build_client,
    build_client_with_accept_probe, call_state_snapshot, init_test_tracing, log_lines_containing,
    shared_relay_map, wait_for_connected, wait_for_sessions, wait_for_stable_session_pair,
};
use iroh::SecretKey;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};
use tokio::time::sleep;

/// A collision won by the callee's own dial must not cancel the open prompt. The caller
/// re-drives its offer on the winning session, which adopts the prompt.
#[tokio::test(flavor = "multi_thread")]
async fn outbound_collision_transfers_accept_prompt_and_completes_call() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    // Bob sorts first, so his outbound dial wins the collision.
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
        .session_id(&peer_a)
        .await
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

#[tokio::test(flavor = "multi_thread")]
async fn accept_on_session_replaced_by_own_dial_answers_redriven_call() {
    accept_on_replaced_session_answers_redriven_call(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn accept_on_session_replaced_by_caller_dial_answers_redriven_call() {
    accept_on_replaced_session_answers_redriven_call(false).await;
}

/// The gated `input_sample_rate` holds Bob's accepted negotiation, so a dial from the
/// collision winner (Bob when `callee_dial_wins`, otherwise Alice) replaces its session
/// before his HelloAck goes out.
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
        .await
        .unwrap();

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

    // Bob answers; the accepted negotiation parks in plan_call_capture before HelloAck.
    let reads_before_answer = input_rate_reads();
    accept_probe_b.accept();
    device_probe_b
        .wait_for(
            DeviceSelectionOperation::InputSampleRate,
            MOCK_DEVICE_ID,
            reads_before_answer + 1,
        )
        .await;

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

/// A session that a peer's own dial is about to replace must not carry the call. The call
/// would end with that session, and nothing would re-drive the offer.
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
    // An app that hears the call end shows no call, so it would ignore the
    // Connected that follows and leave the microphone open with nothing on screen.
    let bob_states = call_state_snapshot(&call_states_b);
    assert!(
        !bob_states
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(..))),
        "bob accepted one call and must not hear it end while it moves to the \
         replacement session: {bob_states:?}"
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
