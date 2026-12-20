//! Network race audit, directory scope: the public start's directory turn.
//!
//! directory-1 and directory-2 were found in the provisional window of a
//! two-turn start, which no longer exists: a start now acquires the slot and
//! notifies the session in one turn. They stay as end-to-end guards of that
//! turn, and C7 and C8 cover the generation tag on the start permit.
//! See docs/findings/2026-12-18-network-race-audit/directory.md

use crate::common::{
    CallbackCapturingAudioHost, DEFAULT_SAMPLE_RATE, DeviceSelectionOperation,
    DeviceSelectionProbe, InputSampleRateGate, MOCK_DEVICE_ID, PendingAcceptProbe,
    StreamErrorProbe, build_client, build_client_with_accept_probe, call_state_snapshot,
    init_test_tracing, shared_relay_map, wait_for_connected, wait_for_sessions,
};
use iroh::SecretKey;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;
use telepathy_audio::devices::{AudioHost, MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::call::slot::{CallSlotSnapshot, CallSlotState};
use telepathy_core::types::{CallState, CodecConfig, Contact};
use tokio_util::sync::CancellationToken;

/// How long a symptom the current code produces within milliseconds may take
/// before the test accepts that it does not happen at all.
const SYMPTOM_WINDOW: Duration = Duration::from_secs(4);

/// The negotiation deadline (`HELLO_TIMEOUT` in `internal.rs`), after which
/// an offer nobody answered resolves on its own.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

fn mock_host() -> MockAudioHost<MockAudioInput, MockAudioOutput> {
    MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    )
}

/// Runtime workers these tests create. Every one of them is blocked while a
/// start is polled by hand (see park_workers), so the count is kept small.
const WORKERS: usize = 2;

/// Blocks every runtime worker in a sleeping task, so no other task (in
/// particular the directory task) can run until the returned counter reaches
/// WORKERS. A test polls a public start by hand in that window; this is how it
/// holds the caller between two directory turns, exactly where a preempted
/// caller (or the web build's init_web_audio().await) would sit.
async fn park_workers() -> Arc<AtomicUsize> {
    let finished = Arc::new(AtomicUsize::new(0));
    for _ in 0..WORKERS {
        let started = Arc::new(AtomicBool::new(false));
        let finished = Arc::clone(&finished);
        let started_in_task = Arc::clone(&started);
        tokio::spawn(async move {
            started_in_task.store(true, Release);
            std::thread::sleep(Duration::from_millis(300));
            finished.fetch_add(1, Release);
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !started.load(Acquire) {
            assert!(
                std::time::Instant::now() < deadline,
                "a runtime worker never picked up the parking task"
            );
            std::hint::spin_loop();
        }
    }
    finished
}

async fn wait_for_workers(finished: &Arc<AtomicUsize>) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while finished.load(Acquire) < WORKERS {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the runtime workers never came back"
        );
        tokio::task::yield_now().await;
    }
}

/// Polls future once with a no-op waker while every worker is blocked, so it
/// stays parked wherever its first suspension point is.
async fn poll_once_parked<F: Future>(future: Pin<&mut F>) -> bool {
    let finished = park_workers().await;
    let pending = future
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending();
    wait_for_workers(&finished).await;
    pending
}

async fn slot<H>(client: &crate::common::ClientHarness<H>) -> CallSlotSnapshot
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    client
        .telepathy
        .call_slot()
        .snapshot()
        .expect("call slot snapshot should succeed")
}

async fn wait_for_slot_state<H>(client: &crate::common::ClientHarness<H>, state: CallSlotState)
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let snapshot = slot(client).await;
        if snapshot.state == state {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for the call slot to become {state:?}; last snapshot={snapshot:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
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

/// Finding directory-1: DirectoryState::hand_off_call notifies whatever session
/// is current for the peer without revalidating that the call slot still holds
/// the reservation. While the public start sits between reserve_call and
/// hand_off_call, the peer's offer matches the provisional pending generation
/// and the user's call connects on it. The late hand-off then stores a
/// start_call permit on the session that no negotiation consumes until the call
/// ends, at which point the idle loop places a brand-new call the user never
/// asked for.
///
/// Expected: after the peer hangs up, the caller stays idle. Observed: the
/// caller's idle loop consumes the stale permit and the peer receives a fresh
/// incoming call prompt.
///
/// A start now acquires the slot and notifies the session in one turn, so the
/// interleaving cannot be set up: by the time B calls, A's session already
/// owns the start and is dialing B. The test stays as an end-to-end guard that
/// crossing offers on a public start leave no stale start behind after the
/// hang-up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn race_audit_directory_hand_off_after_matched_offer_connects_places_a_stale_start() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("audit-directory-1-a".into(), key_a.public().to_string())
        .expect("contact a should be valid");
    let contact_b = Contact::new("audit-directory-1-b".into(), key_b.public().to_string())
        .expect("contact b should be valid");
    let states_a = Arc::new(Mutex::new(Vec::new()));
    let states_b = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_b = PendingAcceptProbe::default();

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec,
        mock_host(),
        states_a.clone(),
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

    // 1. A taps call. Its directory turn has run (the slot is pending for B and
    //    A's session holds the start), but A's start is held before it reads the
    //    reply.
    let operation = CancellationToken::new();
    let mut first = Box::pin(
        client_a
            .telepathy
            .start_call_with_operation(&contact_b, &operation),
    );
    assert!(
        poll_once_parked(first.as_mut()).await,
        "directory-1: the public start must park on its directory reply"
    );
    wait_for_slot_state(&client_a, CallSlotState::PendingOutgoing).await;

    // 2. B calls A while A is dialing B. The crossing offers resolve into one
    //    call on the pending generation A's start acquired.
    client_b
        .telepathy
        .start_call(&contact_a)
        .await
        .expect("B's outgoing call must start");
    wait_for_connected(&states_a, "directory-1 A (callee)").await;
    wait_for_connected(&states_b, "directory-1 B (caller)").await;

    // 3. A's start resumes and reads its reply.
    finish_polled(first.as_mut())
        .await
        .expect("directory-1: A's start must succeed once its turn ran");

    // 4. B hangs up. A's call must end, then A must stay idle and B must not
    //    be prompted again. A stale permit fires as soon as A's idle loop
    //    resumes, so B's prompt count is checked on every poll.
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
            "directory-1: A's call with B never ended; last snapshot={:?}",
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
        "{}; A states={:?}, B states={:?}",
        symptom.as_deref().unwrap_or_default(),
        call_state_snapshot(&states_a),
        call_state_snapshot(&states_b)
    );
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
    assert!(
        symptom.is_none(),
        "directory-1: a hand-off whose reservation the peer's matched offer already consumed \
         must not notify the session: {evidence}"
    );
}

/// Finding directory-2: DirectoryState::reserve_call reports InProgress for a
/// second public start that matches a provisional pending generation, one whose
/// first start has not handed off yet. start_call then returns Ok(()) on the
/// promise that the session is already negotiating. When the first start is
/// cancelled before its hand-off, cancel_call releases the generation and no
/// call is ever placed: the second caller was told success for a call that does
/// not exist.
///
/// Expected: the second start either fails with contention or results in a
/// call. Observed: the second start returns Ok(()) and the slot is Idle.
///
/// A start now hands the call to the session inside its only turn, so by the
/// time the operation is cancelled the session owns the call and nothing is
/// provisional. The second start finds that call (`InProgress`), and the
/// cancellation changes nothing. The test stays as an end-to-end guard that a
/// start answered on a pending generation describes a call the session owns.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn race_audit_directory_concurrent_start_matches_a_provisional_reservation_and_never_calls() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("audit-directory-2-a".into(), key_a.public().to_string())
        .expect("contact a should be valid");
    let contact_b = Contact::new("audit-directory-2-b".into(), key_b.public().to_string())
        .expect("contact b should be valid");
    let states_a = Arc::new(Mutex::new(Vec::new()));
    let states_b = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_b = PendingAcceptProbe::default();

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec,
        mock_host(),
        states_a.clone(),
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

    // 1. A's first start runs its turn (the slot is pending for B and A's
    //    session holds the start) and is held before it reads the reply.
    let operation = CancellationToken::new();
    let mut first = Box::pin(
        client_a
            .telepathy
            .start_call_with_operation(&contact_b, &operation),
    );
    assert!(
        poll_once_parked(first.as_mut()).await,
        "directory-2: the public start must park on its directory reply"
    );
    wait_for_slot_state(&client_a, CallSlotState::PendingOutgoing).await;

    // 2. A's operation is cancelled while the caller is still parked. A second
    //    start for the same contact queues its turn right behind the first's.
    operation.cancel();
    let mut second = Box::pin(client_a.telepathy.start_call(&contact_b));
    assert!(
        poll_once_parked(second.as_mut()).await,
        "directory-2: the second start must park on its directory reply"
    );

    // 3. The first start resumes. Its turn already ran, so the cancellation
    //    changes nothing and the session keeps the call.
    first
        .as_mut()
        .await
        .expect("a start cancelled after its turn is a successful no-op");
    let after_cancel = slot(&client_a).await;

    // 4. Whatever the second start reports must describe a real call.
    let second_result = finish_polled(second.as_mut()).await;
    let settled = tokio::time::timeout(SYMPTOM_WINDOW, async {
        loop {
            let snapshot = slot(&client_a).await;
            if snapshot.state != CallSlotState::Idle {
                break snapshot;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .is_ok();
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
    assert!(
        second_result.is_err() || settled,
        "directory-2: a start that matches a provisional reservation must not report success \
         for a call that never happens: second start returned {second_result:?}, A slot after \
         the first start's cancellation={after_cancel:?}, A states={:?}, B states={:?}",
        call_state_snapshot(&states_a),
        call_state_snapshot(&states_b)
    );
}

/// Coverage C8 (replaces directory-3): A taps call on B while B's own call to
/// A is arriving, then backs out the way the app does: it cancels the start
/// operation and then hangs up (contact_widget.dart calls endCall() after
/// cancelCurrentStartOperation()). Whatever the interleaving of the two
/// offers, at most one call connects on each side, B is told that its connected
/// call ended (a local hang-up is silent on A), both slots return to idle, and
/// neither side keeps an accept prompt open once its slot is idle.
///
/// directory-3 showed the failure when a start took two directory turns: B's
/// offer matched the start's provisional generation and opened A's prompt, and
/// the cancellation then released that generation, so the prompt stayed open
/// on an idle slot that end_call could no longer reach. With one turn the
/// provisional window is gone: A's start has reached A's session before B
/// calls, so B's offer either crosses A's dial or matches it.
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

    // 1. A taps call. The start is polled once while the runtime is parked, so
    //    it sits on its directory reply; the turn then runs and the slot names
    //    B: pending while A dials, or already active once B's side accepted.
    let operation = CancellationToken::new();
    let mut first = Box::pin(
        client_a
            .telepathy
            .start_call_with_operation(&contact_b, &operation),
    );
    assert!(
        poll_once_parked(first.as_mut()).await,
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

    // 2. B calls A while A's start is outstanding. B's offer crosses A's dial
    //    or matches it; any answer is acceptable here.
    let b_start = client_b.telepathy.start_call(&contact_a).await;

    // 3. Wait until the two offers have produced a call on A (or its end), or
    //    A's prompt for B's offer.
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

    // 4. A backs out: the start operation is cancelled, then the user hangs up.
    operation.cancel();
    finish_polled(first.as_mut())
        .await
        .expect("C8: a start the user cancelled reports success");
    client_a.telepathy.end_call().await;

    // 5. Both sides must settle, and a prompt may stay open only while its
    //    slot is pending for that peer. The orphan of directory-3 is a prompt
    //    open on an idle slot, which is visible at once. B's own offer may
    //    legitimately take its HELLO_TIMEOUT to resolve when the two offers
    //    crossed and the transport stalls, so settling gets that long.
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

    // 6. Once settled, nothing may start again on its own.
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
    // A hung up itself, which is silent on the hanging-up side; the peer must
    // learn that its connected call ended.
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

/// Coverage C7: a public start that matches the peer's offer after the user
/// already answered its prompt must not leave a start permit behind. A's
/// accepted negotiation is held in call setup by the InputSampleRateGate,
/// where the slot is still pending for B but no prompt consumes a start any
/// more. A permit stored there outlives the call, and A's idle loop places a
/// new call to B once B hangs up.
///
/// Expected: after B hangs up, A stays idle and B is not prompted again.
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
        .await;
    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    // 1. B calls A and A answers. A's accepted negotiation parks in call setup
    //    with the slot still pending for B.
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

    // 2. A taps call on B while the answer is being set up. The start matches
    //    the pending offer, which is already on its way to a call.
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("C7: a start that matches B's answered offer must not fail");

    // 3. Setup completes and the call connects.
    setup_gate_a.release();
    wait_for_connected(&states_a, "C7 A (callee)").await;
    wait_for_connected(&states_b, "C7 B (caller)").await;

    // 4. B hangs up. A's call must end, then A must stay idle and B must not be
    //    prompted again. A stale permit fires as soon as A's idle loop resumes,
    //    so B's prompt count is checked on every poll.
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
