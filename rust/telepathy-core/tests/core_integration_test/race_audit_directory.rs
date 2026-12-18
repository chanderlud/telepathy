//! Network race audit, directory scope: a public start's reservation between
//! reserve_call and hand_off_call (the directory's provisional window).
//! See docs/findings/2026-12-18-network-race-audit/directory.md

use super::common::{
    DEFAULT_SAMPLE_RATE, PendingAcceptProbe, build_client, build_client_with_accept_probe,
    call_state_snapshot, init_test_tracing, shared_relay_map, wait_for_connected,
    wait_for_sessions,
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
use telepathy_core::types::{CodecConfig, Contact};
use tokio_util::sync::CancellationToken;

/// How long a symptom the current code produces within milliseconds may take
/// before the test accepts that it does not happen at all.
const SYMPTOM_WINDOW: Duration = Duration::from_secs(4);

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

async fn slot<H>(client: &super::common::ClientHarness<H>) -> CallSlotSnapshot
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    client
        .telepathy
        .call_slot()
        .snapshot()
        .expect("call slot snapshot should succeed")
}

async fn wait_for_slot_state<H>(client: &super::common::ClientHarness<H>, state: CallSlotState)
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

    // 1. A taps call. The reservation turn has run (the slot is pending for B),
    //    but A's start is held before its hand-off turn.
    let operation = CancellationToken::new();
    let mut first = Box::pin(
        client_a
            .telepathy
            .start_call_with_operation(&contact_b, &operation),
    );
    assert!(
        poll_once_parked(first.as_mut()).await,
        "directory-1: the public start must park on its reservation reply"
    );
    wait_for_slot_state(&client_a, CallSlotState::PendingOutgoing).await;

    // 2. B calls A. B's Hello matches A's provisional generation; A's prompt
    //    auto-accepts and the call connects on that same generation.
    client_b
        .telepathy
        .start_call(&contact_a)
        .await
        .expect("B's outgoing call must start");
    wait_for_connected(&states_a, "directory-1 A (callee)").await;
    wait_for_connected(&states_b, "directory-1 B (caller)").await;

    // 3. A's start resumes and hands its reservation to the current session.
    finish_polled(first.as_mut())
        .await
        .expect("directory-1: A's start must succeed once a call with B is up");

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

    // 1. A's first start reserves the slot and is held before its hand-off.
    let operation = CancellationToken::new();
    let mut first = Box::pin(
        client_a
            .telepathy
            .start_call_with_operation(&contact_b, &operation),
    );
    assert!(poll_once_parked(first.as_mut()).await);
    wait_for_slot_state(&client_a, CallSlotState::PendingOutgoing).await;

    // 2. A's operation is cancelled while the caller is still parked. A second
    //    start for the same contact queues its reservation behind the first's;
    //    the mailbox is FIFO, so its turn runs before the first's cancellation.
    operation.cancel();
    let mut second = Box::pin(client_a.telepathy.start_call(&contact_b));
    assert!(
        poll_once_parked(second.as_mut()).await,
        "directory-2: the second start must park on its reservation reply"
    );

    // 3. The first start observes the cancellation and releases its acquisition.
    first
        .as_mut()
        .await
        .expect("a start cancelled before hand-off is a successful no-op");
    let after_cancel = slot(&client_a).await;

    // 4. The second start's answer was decided while the first was still
    //    provisional. Whatever it reports must describe a real call.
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

/// Finding directory-3: a cancelled public start releases the exact pending
/// generation it acquired even after the peer's incoming offer has matched that
/// generation and opened the user's accept prompt. The prompt stays open on a
/// slot nobody holds; when the user accepts, the handshake finds the slot idle
/// and the call fails without a single call-state callback.
///
/// Expected: the open prompt keeps its pending generation and accepting
/// connects the call. Observed: cancel_call leaves the slot Idle; accepting
/// produces neither Connected nor CallEnded on the callee, while the caller
/// has already been told HelloAck.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn race_audit_directory_cancelled_provisional_start_orphans_the_matched_offer_prompt() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("audit-directory-3-a".into(), key_a.public().to_string())
        .expect("contact a should be valid");
    let contact_b = Contact::new("audit-directory-3-b".into(), key_b.public().to_string())
        .expect("contact b should be valid");
    let states_a = Arc::new(Mutex::new(Vec::new()));
    let states_b = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_a = PendingAcceptProbe::default();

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
    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec,
        mock_host(),
        states_b.clone(),
    )
    .await;
    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    // 1. A taps call and is held before its hand-off: the slot is pending for B.
    let operation = CancellationToken::new();
    let mut first = Box::pin(
        client_a
            .telepathy
            .start_call_with_operation(&contact_b, &operation),
    );
    assert!(poll_once_parked(first.as_mut()).await);
    wait_for_slot_state(&client_a, CallSlotState::PendingOutgoing).await;

    // 2. B calls A. B's Hello matches A's provisional generation and opens A's
    //    accept prompt; the incoming side owns no release right.
    client_b
        .telepathy
        .start_call(&contact_a)
        .await
        .expect("B's outgoing call must start");
    accept_probe_a.wait_opened().await;
    assert_eq!(
        slot(&client_a).await.state,
        CallSlotState::PendingOutgoing,
        "directory-3 precondition: the open prompt is backed by A's pending generation"
    );

    // 3. A's start is cancelled before hand-off. It owns the acquisition, but
    //    the open prompt now depends on that generation.
    operation.cancel();
    first
        .as_mut()
        .await
        .expect("a start cancelled before hand-off is a successful no-op");
    let after_cancel = slot(&client_a).await;

    // 4. The user accepts B's offer.
    accept_probe_a.accept();
    let connected = tokio::time::timeout(
        SYMPTOM_WINDOW,
        wait_for_connected(&states_a, "directory-3 A"),
    )
    .await
    .is_ok();
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
    assert!(
        connected,
        "directory-3: a cancelled start must not release the pending generation an open offer \
         prompt depends on: A slot after the cancellation={after_cancel:?}, A never reached \
         Connected after accepting; A states={:?}, B states={:?}",
        call_state_snapshot(&states_a),
        call_state_snapshot(&states_b)
    );
}
