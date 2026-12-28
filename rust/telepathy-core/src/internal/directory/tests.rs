//! The directory task: mailbox saturation, closure, drain and late completions.
use super::*;
use crate::internal::call::slot::{CallSlotState, IncomingClaim};
use crate::internal::media::audio::StagedCallInput;
use crate::internal::video::VideoSessions;
use crate::types::CoreEvent;
use iroh::SecretKey;
use std::future::{Future, poll_fn};
use std::pin::pin;
use std::task::Poll;
use tokio::sync::mpsc::unbounded_channel;

const OFFER: u64 = 0x0ff3_0000_0000_0001;

fn notice() -> EndNotice {
    ("Björk is not available".into(), true)
}

fn session() -> Arc<SessionState> {
    Arc::new(SessionState::new(VideoSessions::new(
        String::new(),
        unbounded_channel().0,
    )))
}

fn spawn_directory(slot: &CallSlot) -> DirectoryHandle {
    let (directory, task) = DirectoryHandle::new(slot.clone(), Default::default());
    tokio::spawn(task.run());
    directory
}

async fn incoming(directory: &DirectoryHandle, peer: PublicKey, session: Uuid) -> CallId {
    let offer = PromptOffer {
        offer_id: OFFER,
        deadline: tokio::time::Instant::now() + crate::internal::HELLO_TIMEOUT,
    };
    match directory.reserve_incoming(peer, session, offer, None).await {
        IncomingReservation::Claimed(IncomingClaim::Prompting { call, .. }) => call,
        _ => panic!("the current session must ask the user"),
    }
}

async fn publish(directory: &DirectoryHandle, peer: PublicKey) -> Arc<SessionState> {
    let session = session();
    assert!(matches!(
        directory
            .admit(peer, Arc::clone(&session), true, Default::default())
            .await,
        Admission::Published { .. }
    ));
    session
}

fn poll_once<F: Future>(future: std::pin::Pin<&mut F>) -> bool {
    let waker = std::task::Waker::noop();
    future
        .poll(&mut std::task::Context::from_waker(waker))
        .is_pending()
}

/// A public start on `peer` that is not cancelled.
async fn start(directory: &DirectoryHandle, peer: PublicKey) -> CallStart {
    directory
        .start_call(peer, CancellationToken::new(), StagedCallInput::default())
        .await
}

/// Whether `session` holds a start permit the idle loop would act on. A stale
/// permit is consumed and discarded by the check.
fn dial_permit_ready(session: &SessionState, slot: &CallSlot) -> bool {
    let mut requested = pin!(session.start_call_requested(slot));
    requested
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        .is_ready()
}

#[tokio::test]
async fn start_dropped_before_its_turn_ran_under_a_full_mailbox_places_no_call() {
    let slot = CallSlot::default();
    let directory = spawn_directory(&slot);
    let peer = SecretKey::generate().public();
    let session = publish(&directory, peer).await;

    // The task runs only when this test yields, so the mailbox fills here.
    for _ in 0..DIRECTORY_QUEUE_CAPACITY - 1 {
        assert!(directory.turns.try_send(Box::new(|_| {})).is_ok());
    }
    {
        let mut start = pin!(start(&directory, peer));
        assert!(
            poll_once(start.as_mut()),
            "the start is queued and waits for its reply"
        );
        let mut saturated = pin!(directory.relation(peer, Uuid::new_v4()));
        assert!(
            poll_once(saturated.as_mut()),
            "a full mailbox makes further requests wait for capacity"
        );
    }

    // Let the task run every queued turn, including the abandoned start. The
    // start went away before its turn ran, so it must leave nothing behind.
    let _ = directory.sessions().await;
    assert_eq!(
        slot.current(),
        CallSlotState::Idle,
        "a start whose requester went before its turn ran must not acquire the slot"
    );
    assert!(
        !dial_permit_ready(&session, &slot),
        "no session may have been notified for the abandoned start"
    );
    assert!(matches!(
        start(&directory, peer).await,
        CallStart::Started(_)
    ));
    assert_eq!(slot.current(), CallSlotState::PendingOutgoing);
}

#[tokio::test]
async fn start_dropped_after_its_turn_ran_still_hands_the_call_to_the_session() {
    let slot = CallSlot::default();
    let directory = spawn_directory(&slot);
    let peer = SecretKey::generate().public();
    let session = publish(&directory, peer).await;

    {
        let mut start = pin!(start(&directory, peer));
        assert!(
            poll_once(start.as_mut()),
            "the start is queued and waits for its reply"
        );
        // Turns run in order, so the start's turn has replied once this returns.
        let _ = directory.sessions().await;
        assert_eq!(
            slot.current(),
            CallSlotState::PendingOutgoing,
            "the turn acquired the slot, notified the session and delivered its reply"
        );
    }

    // The session was notified inside the turn, so the requester has nothing to undo.
    assert_eq!(
        slot.current(),
        CallSlotState::PendingOutgoing,
        "a start whose requester went after its turn ran keeps its call"
    );
    assert!(
        dial_permit_ready(&session, &slot),
        "the session must still hold the start the turn issued"
    );
    assert!(
        matches!(start(&directory, peer).await, CallStart::InProgress(_)),
        "a second start finds the session's own call and places no other"
    );
}

/// The user accepts an offer whose negotiation is gone before it learned that the prompt is
/// open. The call waits for the caller like any other accepted one, and then ends.
#[tokio::test(start_paused = true)]
async fn an_answer_to_an_offer_whose_reservation_nobody_read_is_held() {
    let slot = CallSlot::default();
    let directory = spawn_directory(&slot);
    let peer = SecretKey::generate().public();
    let session = publish(&directory, peer).await;
    {
        let mut reservation = pin!(incoming(&directory, peer, session.id));
        assert!(poll_once(reservation.as_mut()));
        let _ = directory.sessions().await;
        assert_eq!(slot.current(), CallSlotState::PendingIncoming);
        assert!(matches!(
            start(&directory, peer).await,
            CallStart::Started(_)
        ));
    }
    assert_eq!(slot.current(), CallSlotState::AwaitingRedrive);

    tokio::time::sleep(REDRIVE_WINDOW + std::time::Duration::from_millis(1)).await;
    assert_eq!(slot.current(), CallSlotState::Idle);
}

#[tokio::test]
async fn incoming_candidate_lease_dropped_while_the_mailbox_is_full_is_still_observed() {
    let slot = CallSlot::default();
    let directory = spawn_directory(&slot);
    let peer = SecretKey::generate().public();
    let attempt = directory.begin_direct_attempt(peer).await;
    let lease = directory
        .hand_off_incoming_candidate(peer)
        .await
        .expect("a live attempt accepts an inbound candidate");
    directory.complete_direct_attempt(peer, attempt).await;
    assert!(directory.is_current_direct_attempt(peer, attempt).await);

    for _ in 0..DIRECTORY_QUEUE_CAPACITY {
        assert!(directory.turns.try_send(Box::new(|_| {})).is_ok());
    }
    drop(lease);
    // The completion is polled ahead of queued turns.
    assert!(!directory.is_current_direct_attempt(peer, attempt).await);
}

#[tokio::test]
async fn closed_directory_answers_as_if_every_session_were_absent() {
    let slot = CallSlot::default();
    let directory = spawn_directory(&slot);
    let peer = SecretKey::generate().public();
    let accepted = publish(&directory, peer).await;
    let incoming = incoming(&directory, peer, accepted.id).await;

    directory.close().await;
    assert_eq!(
        directory.relation(peer, accepted.id).await,
        SessionRelation::Absent
    );
    assert!(matches!(
        start(&directory, peer).await,
        CallStart::NoSession
    ));
    assert!(matches!(
        directory
            .admit(peer, session(), true, Default::default())
            .await,
        Admission::Stopped
    ));
    directory
        .settle(peer, accepted.id, incoming, false, notice())
        .await;
    assert_eq!(
        slot.current(),
        CallSlotState::Idle,
        "incoming ownership is released when no session remains"
    );
}

/// A connection worker looks its contact up before the directory turn that
/// publishes the session. Whatever ended the worker in between has to win.
#[tokio::test]
async fn a_session_whose_scope_was_cancelled_is_not_published() {
    let directory = spawn_directory(&CallSlot::default());
    let peer = SecretKey::generate().public();
    for ended in 0..3 {
        let scopes: [CancellationToken; 3] = Default::default();
        scopes[ended].cancel();
        assert!(matches!(
            directory.admit(peer, session(), true, scopes).await,
            Admission::Stopped
        ));
    }
    assert!(directory.session(&peer).await.is_none());
}

#[tokio::test]
async fn late_completion_from_a_previous_iteration_cannot_end_a_new_attempt() {
    let slot = CallSlot::default();
    let previous = spawn_directory(&slot);
    let peer = SecretKey::generate().public();
    let stale = previous.begin_direct_attempt(peer).await;
    previous.close().await;

    let current = spawn_directory(&slot);
    let fresh = current.begin_direct_attempt(peer).await;
    assert_eq!(stale, fresh, "each iteration numbers its own attempts");
    previous.complete_direct_attempt(peer, stale).await;
    assert!(
        current.is_current_direct_attempt(peer, fresh).await,
        "a worker bound to the closed directory cannot reach its successor"
    );
}

#[tokio::test]
async fn drain_rejects_new_work_and_keeps_serving_cleanup() {
    let slot = CallSlot::default();
    let directory = spawn_directory(&slot);
    let peer = SecretKey::generate().public();
    let drained = publish(&directory, peer).await;
    let incoming = incoming(&directory, peer, drained.id).await;

    let sessions = directory.drain(|| {}).await;
    assert_eq!(sessions.len(), 1);
    assert!(drained.stop_session.is_cancelled());
    assert_eq!(slot.current(), CallSlotState::Idle);
    assert!(matches!(
        directory
            .admit(peer, session(), true, Default::default())
            .await,
        Admission::Stopped
    ));
    directory.begin_direct_attempt(peer).await;
    assert!(matches!(
        start(&directory, peer).await,
        CallStart::NoSession
    ));

    // Cleanup from a drained session still gets an answer.
    assert!(matches!(
        directory
            .retire(peer, drained.id, None, notice())
            .await
            .unwrap(),
        Retirement::Done {
            still_current: false
        }
    ));
    directory
        .settle(peer, drained.id, incoming, false, notice())
        .await;
}

#[tokio::test]
async fn shutdown_wakes_a_predecessor_waiting_on_a_parked_candidate() {
    let slot = CallSlot::default();
    let directory = spawn_directory(&slot);
    let peer = SecretKey::generate().public();
    let predecessor = publish(&directory, peer).await;
    let Admission::Deferred { candidate, .. } = directory
        .admit(peer, session(), false, Default::default())
        .await
    else {
        panic!("a losing connection waits behind the live predecessor");
    };
    let Retirement::WaitForCandidate(resolution) = directory
        .retire(peer, predecessor.id, None, notice())
        .await
        .unwrap()
    else {
        panic!("the predecessor waits for its candidate");
    };
    let mut waiting = pin!(resolution.completed());
    assert!(poll_once(waiting.as_mut()));

    directory.drain(|| {}).await;
    tokio::time::timeout(std::time::Duration::from_secs(1), waiting)
        .await
        .expect("drain must wake the predecessor while the candidate lease is still held");
    assert!(matches!(
        directory
            .retire(peer, predecessor.id, Some(resolution.id()), notice())
            .await
            .unwrap(),
        Retirement::Done {
            still_current: false,
            ..
        }
    ));
    drop(candidate);
}

#[tokio::test]
async fn unexpected_exit_wakes_waiting_starts_and_reports_closure() {
    let slot = CallSlot::default();
    let directory = spawn_directory(&slot);
    let peer = SecretKey::generate().public();
    directory.begin_direct_attempt(peer).await;
    let CallStart::Wait(mut changes) = start(&directory, peer).await else {
        panic!("a live attempt can still publish a session");
    };

    assert!(
        directory
            .turn(|_| panic!("a transition failed"))
            .await
            .is_err()
    );
    tokio::time::timeout(std::time::Duration::from_secs(1), directory.exited())
        .await
        .expect("a failed turn must end the task");
    assert!(
        poll_fn(|cx| Poll::Ready(pin!(changes.changed()).poll(cx)))
            .await
            .is_ready(),
        "a start waiting on availability must wake"
    );
    assert!(matches!(
        start(&directory, peer).await,
        CallStart::NoSession
    ));
}

#[tokio::test]
async fn failed_directory_signals_the_sessions_and_candidates_it_held() {
    let slot = CallSlot::default();
    let directory = spawn_directory(&slot);
    let peer = SecretKey::generate().public();
    let established = publish(&directory, peer).await;
    let bystander = publish(&directory, SecretKey::generate().public()).await;
    let Admission::Deferred { candidate, .. } = directory
        .admit(peer, session(), false, Default::default())
        .await
    else {
        panic!("a losing connection waits behind the live predecessor");
    };
    assert!(matches!(
        start(&directory, peer).await,
        CallStart::Started(_)
    ));

    assert!(
        directory
            .turn(|_| panic!("a transition failed"))
            .await
            .is_err()
    );
    tokio::time::timeout(std::time::Duration::from_secs(1), directory.exited())
        .await
        .expect("a failed turn must end the task");

    assert!(
        directory.drain(|| {}).await.is_empty(),
        "the iteration's drain can no longer reach these sessions"
    );
    assert!(
        established.stop_session.is_cancelled(),
        "an established session stops only on its token, so the directory must signal it"
    );
    assert!(bystander.stop_session.is_cancelled());
    assert!(
        candidate.is_cancelled(),
        "a deferred candidate must not wait on a directory that is gone"
    );
    assert_eq!(
        slot.current(),
        CallSlotState::Idle,
        "the next iteration must not place a call the user made on this one"
    );
}

/// A pending outgoing call that waits for a replacement hears of one that arrives after
/// it looked, because it subscribed in the turn that found none.
#[tokio::test]
async fn a_replacement_that_arrives_after_the_look_wakes_the_waiting_call() {
    let slot = CallSlot::default();
    let directory = spawn_directory(&slot);
    let amara = SecretKey::generate().public();
    let bjorn = SecretKey::generate().public();
    let calling = publish(&directory, amara).await;

    // A deferred candidate behind the calling session.
    let Some(Replacement::Wait(changes)) =
        directory.replacement_for(amara, calling.id, false).await
    else {
        panic!("nothing replaces the session yet");
    };
    assert!(!changes.has_changed().unwrap());
    let Admission::Deferred {
        candidate: lease, ..
    } = directory
        .admit(amara, session(), false, Default::default())
        .await
    else {
        panic!("a losing connection must wait behind the live session");
    };
    assert!(
        changes.has_changed().unwrap(),
        "the candidate must wake the call without another look"
    );
    assert!(matches!(
        directory.replacement_for(amara, calling.id, false).await,
        Some(Replacement::Candidate)
    ));
    // The look that leaves the call to the candidate makes it owe the call's end.
    assert!(matches!(
        directory.replacement_for(amara, calling.id, true).await,
        Some(Replacement::Candidate)
    ));
    drop(lease);
    let Retirement::WaitForCandidate(resolution) = directory
        .retire(amara, calling.id, None, notice())
        .await
        .unwrap()
    else {
        panic!("a candidate that owes the call's end stays until the session retires");
    };
    assert!(resolution.aborted_with_terminal());

    // A session that replaces the calling one outright.
    let calling = publish(&directory, bjorn).await;
    let Some(Replacement::Wait(changes)) = directory.replacement_for(bjorn, calling.id, true).await
    else {
        panic!("nothing replaces the session yet");
    };
    publish(&directory, bjorn).await;
    assert!(changes.has_changed().unwrap());
    assert!(matches!(
        directory.replacement_for(bjorn, calling.id, true).await,
        Some(Replacement::Replaced)
    ));

    // A closed directory has nothing to wait for.
    directory.close().await;
    assert!(
        directory
            .replacement_for(bjorn, calling.id, true)
            .await
            .is_none()
    );
}

/// The manager restarts with the same identity, and later with another one.
#[tokio::test]
async fn a_restart_keeps_the_hang_ups_of_its_identity_only() {
    const OFFER: u64 = 0x5f3a_9c1e_d2b4_8e07;
    let key = || SecretKey::generate().public();
    let (ines, work_profile, peer) = (key(), key(), key());
    let directories = CurrentDirectory::default();
    let restart_as = |identity| {
        let (directory, _task) = DirectoryHandle::new(CallSlot::default(), Default::default());
        directories.install(&directory, identity);
        directory
    };
    restart_as(ines);
    directories.record_withdrawn_offer(peer, OFFER);

    let restarted = restart_as(ines);
    let session = uuid::Uuid::new_v4();
    assert_eq!(restarted.withdrawn().take_unsent(peer, session), [OFFER]);

    let switched = restart_as(work_profile);
    let session = uuid::Uuid::new_v4();
    assert!(switched.withdrawn().take_unsent(peer, session).is_empty());
}

#[tokio::test]
async fn a_handle_answers_from_its_own_directory() {
    let slot = CallSlot::default();
    let directory = spawn_directory(&slot);
    let [peer, stranger] = [(); 2].map(|()| SecretKey::generate().public());
    let replaced = publish(&directory, peer).await;
    let current = publish(&directory, peer).await;

    assert!(directory.is_current(peer, current.id).await);
    assert!(!directory.is_current(peer, replaced.id).await);
    assert!(directory.report_session_again(peer).await);
    assert!(!directory.report_session_again(stranger).await);
    directory.notify_members(vec![peer], 7).await;
    assert_eq!(current.take_room_reconcile_generation(), Some(7));

    directory.begin_outbound_attempt(peer).await;
    let latest = directory.begin_outbound_attempt(peer).await;
    assert_eq!(directory.outbound_generation(peer).await, latest);
    assert_eq!(directory.outbound_generation(stranger).await, 0);
    let _dial = directory.begin_dial(peer, 0).await;
    assert!(directory.dials().in_flight(peer) && !directory.dials().in_flight(stranger));

    let CallStart::Started(call) = start(&directory, peer).await else {
        panic!("the current session can place a call");
    };
    assert!(directory.may_place(peer, current.id, call).await);
    assert!(!directory.may_place(peer, replaced.id, call).await);
    directory
        .end_call_on_session_error(peer, current.id, notice())
        .await;
    assert_eq!(slot.current(), CallSlotState::Idle);

    let ringing = incoming(&directory, peer, current.id).await;
    directory.end_ringing(peer, replaced.id, ringing).await;
    assert_eq!(slot.current(), CallSlotState::PendingIncoming);
    directory.end_ringing(peer, current.id, ringing).await;
    assert_eq!(slot.current(), CallSlotState::Idle);

    // An offer the caller withdrew does not ask the user any more.
    directory.incoming_offers().receive(peer, OFFER + 1);
    directory.withdraw_incoming(peer, OFFER + 1);
    let offer = PromptOffer {
        offer_id: OFFER + 1,
        deadline: tokio::time::Instant::now() + crate::internal::HELLO_TIMEOUT,
    };
    let withdrawn = directory
        .reserve_incoming(peer, current.id, offer, None)
        .await;
    assert!(!matches!(
        withdrawn,
        IncomingReservation::Claimed(IncomingClaim::Prompting { .. })
    ));
    assert_eq!(slot.current(), CallSlotState::Idle);
}

#[tokio::test]
async fn a_status_is_told_exactly_when_the_directory_decides_so() {
    let told = Arc::new(StdMutex::new(Vec::new()));
    let events = {
        let told = Arc::clone(&told);
        FrontendEvents::new(Arc::new(move |event| {
            if let CoreEvent::Session { status, .. } = event {
                told.lock().unwrap().push(format!("{status:?}"));
            }
            Box::pin(async { Ok(()) })
        }))
    };
    let slot = CallSlot::default();
    let directory = spawn_directory(&slot);
    let peer = SecretKey::generate().public();
    let older = directory.begin_outbound_attempt(peer).await;
    let dial = directory.begin_outbound_attempt(peer).await;
    let connected = SessionStatus::Connected {
        relayed: false,
        remote_address: "203.0.113.7".into(),
    };
    let emit = |generation, status, wait| {
        directory.emit_outbound_status(peer, generation, status, events.clone(), wait)
    };

    let (decision, answered) = emit(dial, SessionStatus::Connecting, true).await;
    assert_eq!(decision, StatusDecision::Emit);
    answered
        .expect("the dial waits for the answer")
        .await
        .unwrap();
    let (decision, answered) = emit(older, SessionStatus::Inactive, true).await;
    assert_eq!(decision, StatusDecision::Stale);
    assert!(answered.is_none());

    let session = publish(&directory, peer).await;
    for id in [Uuid::new_v4(), session.id] {
        directory
            .report_connected(peer, id, connected.clone(), events.clone())
            .await;
    }
    let ended = directory.emit_inactive(peer, dial, events.clone()).await;
    assert_eq!(ended, StatusDecision::SuppressedActiveSession);
    directory
        .retire(peer, session.id, None, notice())
        .await
        .unwrap();
    let ended = directory.emit_inactive(peer, dial, events.clone()).await;
    assert_eq!(ended, StatusDecision::Emit);

    events.flush_invocations().await;
    let expected = [
        SessionStatus::Connecting,
        connected,
        SessionStatus::Inactive,
    ];
    assert_eq!(
        *told.lock().unwrap(),
        expected.map(|status| format!("{status:?}"))
    );
}

/// A room can outlive a manager iteration, so it asks whichever directory is live.
#[tokio::test]
async fn only_the_live_directory_answers_for_rooms_and_public_operations() {
    let slot = CallSlot::default();
    let identity = SecretKey::generate().public();
    let peer = SecretKey::generate().public();
    let directories = Arc::new(CurrentDirectory::default());
    let rooms = RoomSessions::new(Arc::clone(&directories));
    assert!(!rooms.is_current(peer, Uuid::new_v4()).await);

    let ended = spawn_directory(&slot);
    let old_session = publish(&ended, peer).await;
    directories.install(&ended, identity);
    assert!(rooms.is_current(peer, old_session.id).await);
    let live = spawn_directory(&slot);
    let session = publish(&live, peer).await;
    directories.install(&live, identity);

    directories.withdraw(&ended);

    assert_eq!(directories.session(&peer).await.unwrap().id, session.id);
    assert!(rooms.is_current(peer, session.id).await);
    assert!(!rooms.is_current(peer, old_session.id).await);
    rooms.notify_members(&[peer], 3).await;
    assert_eq!(session.take_room_reconcile_generation(), Some(3));
    assert_eq!(old_session.take_room_reconcile_generation(), None);

    directories.withdraw(&live);
    assert!(directories.get().is_none());
    assert!(!rooms.is_current(peer, session.id).await);
}
