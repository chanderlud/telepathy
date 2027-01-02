//! Races between a public start and the peer's offer. See
//! docs/findings/2026-12-18-network-race-audit/directory.md

use crate::harness::{
    CallbackCapturingAudioHost, DEFAULT_SAMPLE_RATE, DeviceSelectionOperation,
    DeviceSelectionProbe, InputSampleRateGate, MOCK_DEVICE_ID, PendingAcceptProbe,
    StreamErrorProbe, assert_no_busy_end, assert_no_call_ended_before_connected, build_client,
    build_client_with_accept_probe, call_state_snapshot, init_test_tracing, shared_relay_map,
    wait_for_connected, wait_for_sessions,
};
use iroh::SecretKey;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, mpsc};
use std::task::{Context, Poll, Waker};
use std::time::Duration;
use telepathy_audio::devices::{AudioHost, MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::engine::call::slot::{CallSlotSnapshot, CallSlotState};
use telepathy_core::types::{CallState, CodecConfig, Contact};
use tokio_util::sync::CancellationToken;

/// How long to watch for a symptom that would appear within milliseconds.
const SYMPTOM_WINDOW: Duration = Duration::from_secs(4);

/// `HELLO_TIMEOUT` in `engine/mod.rs`.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// Runtime workers these tests create. Every one of them is blocked while a
/// start is polled by hand (see park_workers), so the count is kept small.
const WORKERS: usize = 2;

fn mock_host() -> MockAudioHost<MockAudioInput, MockAudioOutput> {
    MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    )
}

/// Parks every runtime worker until the returned senders are dropped. The
/// hand-poll must be the only work that can make progress in that interval.
fn park_workers() -> Vec<mpsc::Sender<()>> {
    let (entered, arrivals) = mpsc::channel();
    let mut parked = Vec::with_capacity(WORKERS);
    for _ in 0..WORKERS {
        let (release, released) = mpsc::channel();
        let entered = entered.clone();
        parked.push(release);
        tokio::spawn(async move {
            let _ = entered.send(());
            let _ = released.recv();
        });
    }
    for _ in 0..WORKERS {
        arrivals
            .recv_timeout(Duration::from_secs(10))
            .expect("a runtime worker never entered the parking task");
    }
    parked
}

/// Polls the future once while every worker is blocked, leaving it at its
/// first suspension point until the workers are released.
fn poll_once_parked<F: Future>(future: Pin<&mut F>) -> bool {
    let parked = park_workers();
    let pending = future
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending();
    drop(parked);
    pending
}

async fn slot<H>(client: &crate::harness::ClientHarness<H>) -> CallSlotSnapshot
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    client.telepathy.call_slot().snapshot()
}

/// Polls a future that was first polled by poll_once_parked to completion once its
/// pending directory reply has arrived, yielding to the runtime between polls.
async fn finish_polled<F: Future>(mut future: Pin<&mut F>) -> F::Output {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let poll = std::future::poll_fn(|cx| Poll::Ready(future.as_mut().poll(cx)));
        match tokio::time::timeout(Duration::from_millis(200), poll).await {
            Ok(Poll::Ready(output)) => return output,
            Ok(Poll::Pending) => {}
            Err(_elapsed) => {}
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "a start parked on its directory reply never resumed"
        );
        tokio::task::yield_now().await;
    }
}

/// A backs out while B's offer arrives, as the app does: it cancels the start and then
/// hangs up. Whether B's offer crosses A's dial or matches it, no prompt may stay open on
/// an idle slot, where `end_call` cannot reach it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn race_audit_directory_start_cancelled_while_the_peer_calls_leaves_no_prompt_on_an_idle_slot()
 {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("Ingrid Bergström".into(), key_a.public().to_string())
        .expect("contact a should be valid");
    let contact_b = Contact::new("Mateus Conceição".into(), key_b.public().to_string())
        .expect("contact b should be valid");
    let states_a = Arc::new(Mutex::new(Vec::new()));
    let states_b = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_a = PendingAcceptProbe::default();
    let accept_probe_b = PendingAcceptProbe::default();

    let client_a = build_client_with_accept_probe(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec,
        mock_host(),
        states_a.clone(),
        accept_probe_a.clone(),
    )
    .await;
    let client_b = build_client_with_accept_probe(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec,
        mock_host(),
        states_b.clone(),
        accept_probe_b.clone(),
    )
    .await;
    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    let operation = CancellationToken::new();
    let mut first = Box::pin(
        client_a
            .telepathy
            .start_call_with_operation(&contact_b, &operation),
    );
    assert!(
        poll_once_parked(first.as_mut()),
        "C8: the public start must wait on its directory reply"
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let snapshot = slot(&client_a).await;
        if snapshot.direct_peer == Some(contact_b.peer_id) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "C8 precondition: A's start never acquired the slot; last snapshot={snapshot:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let after_start = slot(&client_a).await;

    // B's offer crosses A's dial or matches it, so any answer is acceptable here.
    let b_start = client_b.telepathy.start_call(&contact_a).await;

    let reacted = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let states = call_state_snapshot(&states_a);
            if accept_probe_a.opened.load(Relaxed) > 0
                || states
                    .iter()
                    .any(|state| matches!(state, CallState::Connected | CallState::CallEnded(..)))
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .is_ok();
    assert!(
        reacted,
        "C8 precondition: A never reacted to B's offer; A slot={:?}, B slot={:?}, B start={b_start:?}",
        slot(&client_a).await,
        slot(&client_b).await
    );

    operation.cancel();
    finish_polled(first.as_mut())
        .await
        .expect("C8: a start the user cancelled reports success");
    client_a.telepathy.end_call().await;

    // B's own offer may take its whole `HELLO_TIMEOUT` to resolve when the two offers
    // crossed.
    let open_prompts = |probe: &PendingAcceptProbe| {
        probe.opened.load(Relaxed) - probe.cancelled.load(Relaxed) - probe.accepted.load(Relaxed)
    };
    let deadline = tokio::time::Instant::now() + HELLO_TIMEOUT + Duration::from_secs(5);
    let mut failure = None;
    loop {
        let (snapshot_a, snapshot_b) = (slot(&client_a).await, slot(&client_b).await);
        let (open_a, open_b) = (open_prompts(&accept_probe_a), open_prompts(&accept_probe_b));
        for (side, snapshot, open) in [("A", snapshot_a, open_a), ("B", snapshot_b, open_b)] {
            if snapshot.state == CallSlotState::Idle && open > 0 {
                failure = Some(format!(
                    "{side}'s accept prompt stayed open on an idle slot after A cancelled and \
                     hung up: {side} slot={snapshot:?}, prompts open: A={open_a}, B={open_b}"
                ));
            }
        }
        if failure.is_some() {
            break;
        }
        if snapshot_a.state == CallSlotState::Idle
            && snapshot_b.state == CallSlotState::Idle
            && open_a == 0
            && open_b == 0
        {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            failure = Some(format!(
                "the calls did not settle after A cancelled and hung up: A slot={snapshot_a:?}, \
                 B slot={snapshot_b:?}, prompts still open: A={open_a}, B={open_b}"
            ));
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Once settled, nothing may start again on its own.
    if failure.is_none() {
        let prompts_before = (
            accept_probe_a.opened.load(Relaxed),
            accept_probe_b.opened.load(Relaxed),
        );
        let deadline = tokio::time::Instant::now() + SYMPTOM_WINDOW;
        while failure.is_none() && tokio::time::Instant::now() < deadline {
            let (snapshot_a, snapshot_b) = (slot(&client_a).await, slot(&client_b).await);
            if snapshot_a.state != CallSlotState::Idle
                || snapshot_b.state != CallSlotState::Idle
                || (
                    accept_probe_a.opened.load(Relaxed),
                    accept_probe_b.opened.load(Relaxed),
                ) != prompts_before
            {
                failure = Some(format!(
                    "a call started again after both sides settled: A slot={snapshot_a:?}, \
                     B slot={snapshot_b:?}"
                ));
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    let (calls_a, calls_b) = (
        call_state_snapshot(&states_a),
        call_state_snapshot(&states_b),
    );
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
    assert!(
        failure.is_none(),
        "C8: {}; A slot after its start={after_start:?}, B start={b_start:?}, A states={calls_a:?}, \
         B states={calls_b:?}",
        failure.as_deref().unwrap_or_default()
    );
    let connected = |calls: &[CallState]| {
        calls
            .iter()
            .filter(|state| matches!(state, CallState::Connected))
            .count()
    };
    let (connected_a, connected_b) = (connected(&calls_a), connected(&calls_b));
    assert!(
        connected_a <= 1 && connected_b <= 1,
        "C8: crossing offers must connect at most one call: A saw {connected_a} in {calls_a:?}, \
         B saw {connected_b} in {calls_b:?}"
    );
    assert_eq!(
        connected_a, connected_b,
        "C8: a direct call connects on both sides or neither: A={calls_a:?}, B={calls_b:?}"
    );
    // A hang-up is silent on the side that hangs up.
    if connected_b == 1 {
        assert!(
            matches!(calls_b.last(), Some(CallState::CallEnded(..))),
            "C8: B's connected call must end with CallEnded after A hung up: {calls_b:?}"
        );
        assert!(
            matches!(
                calls_a.last(),
                Some(CallState::Connected | CallState::CallEnded(..))
            ),
            "C8: A's connected call must be over after A hung up: {calls_a:?}"
        );
    }
}

/// The gate holds A's accepted negotiation in call setup, where the slot is still pending
/// for B but no prompt consumes a start any more. A start permit stored there would place
/// a new call once B hangs up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn race_audit_directory_start_matching_an_answered_prompt_places_no_call_after_hang_up() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("Aoife Ní Bhriain".into(), key_a.public().to_string())
        .expect("contact a should be valid");
    let contact_b = Contact::new("Dmitri Sokolov".into(), key_b.public().to_string())
        .expect("contact b should be valid");
    let states_a = Arc::new(Mutex::new(Vec::new()));
    let states_b = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_a = PendingAcceptProbe::default();
    let accept_probe_b = PendingAcceptProbe::default();
    let device_probe_a = DeviceSelectionProbe::default();
    let setup_gate_a = InputSampleRateGate::default();
    let host_a = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
        .with_device_selection_probe(device_probe_a.clone())
        .with_input_sample_rate_gate(setup_gate_a.clone());
    let input_rate_reads = || {
        device_probe_a
            .snapshot()
            .iter()
            .filter(|(operation, _)| *operation == DeviceSelectionOperation::InputSampleRate)
            .count()
    };

    let client_a = build_client_with_accept_probe(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec,
        host_a,
        states_a.clone(),
        accept_probe_a.clone(),
    )
    .await;
    let client_b = build_client_with_accept_probe(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec,
        mock_host(),
        states_b.clone(),
        accept_probe_b.clone(),
    )
    .await;
    client_a
        .telepathy
        .set_input_device(Some(MOCK_DEVICE_ID.to_string()))
        .await
        .unwrap();
    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_b
        .telepathy
        .start_call(&contact_a)
        .await
        .expect("B's outgoing call must start");
    accept_probe_a.wait_opened().await;
    let reads_before_answer = input_rate_reads();
    accept_probe_a.accept();
    device_probe_a
        .wait_for(
            DeviceSelectionOperation::InputSampleRate,
            MOCK_DEVICE_ID,
            reads_before_answer + 1,
        )
        .await;
    let answered = slot(&client_a).await;
    assert_eq!(
        answered.state,
        CallSlotState::PendingIncoming,
        "C7 precondition: the answered offer is still pending while A sets up the call"
    );

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("C7: a start that matches B's answered offer must not fail");

    setup_gate_a.release();
    wait_for_connected(&states_a, "C7 A (callee)").await;
    wait_for_connected(&states_b, "C7 B (caller)").await;

    // A stale permit fires as soon as A's idle loop resumes, so every poll checks B's
    // prompts.
    let prompts_before = accept_probe_b.opened.load(Relaxed);
    client_b.telepathy.end_call().await;
    let mut symptom = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while slot(&client_a).await.state != CallSlotState::Idle {
        let prompts = accept_probe_b.opened.load(Relaxed);
        if prompts != prompts_before {
            symptom = Some(format!(
                "after B hung up, A placed a new call while its own call was still ending \
                 (A slot={:?}, incoming prompts B saw={prompts})",
                slot(&client_a).await
            ));
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "C7: A's call with B never ended; last snapshot={:?}",
            slot(&client_a).await
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let deadline = tokio::time::Instant::now() + SYMPTOM_WINDOW;
    while symptom.is_none() && tokio::time::Instant::now() < deadline {
        let snapshot_a = slot(&client_a).await;
        let prompts = accept_probe_b.opened.load(Relaxed);
        if snapshot_a.state != CallSlotState::Idle || prompts != prompts_before {
            symptom = Some(format!(
                "after B hung up, A placed a new call (A slot={snapshot_a:?}, incoming \
                 prompts B saw={prompts})"
            ));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let evidence = format!(
        "{}; answered offer={answered:?}, A states={:?}, B states={:?}",
        symptom.as_deref().unwrap_or_default(),
        call_state_snapshot(&states_a),
        call_state_snapshot(&states_b)
    );
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
    assert!(
        symptom.is_none(),
        "C7: a start that matched an offer the user already answered must not place a call \
         after that call ends: {evidence}"
    );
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
