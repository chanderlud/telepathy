//! The directory task: mailbox saturation, closure, drain and late completions.
use super::*;
use crate::internal::call::slot::CallSlotState;
use crate::internal::video::VideoSessions;
use iroh::SecretKey;
use std::future::{Future, poll_fn};
use std::pin::pin;
use std::task::Poll;
use tokio::sync::mpsc::{channel, unbounded_channel};

fn session() -> Arc<SessionState> {
    let (messages, _receiver) = channel(1);
    Arc::new(SessionState::new(
        &messages,
        VideoSessions::new(String::new(), unbounded_channel().0),
    ))
}

fn spawn_directory(slot: &CallSlot) -> DirectoryHandle {
    let (directory, task) = DirectoryHandle::new(slot.clone(), Default::default());
    tokio::spawn(task.run());
    directory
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

#[tokio::test]
async fn dropped_reservation_reply_releases_only_that_acquisition_under_a_full_mailbox() {
    let slot = CallSlot::default();
    let directory = spawn_directory(&slot);
    let peer = SecretKey::generate().public();
    publish(&directory, peer).await;

    // The task runs only when this test yields, so the mailbox fills here.
    for _ in 0..DIRECTORY_QUEUE_CAPACITY - 1 {
        assert!(directory.turns.try_send(Box::new(|_| {})).is_ok());
    }
    {
        let mut reservation = pin!(directory.reserve_call(peer));
        assert!(
            poll_once(reservation.as_mut()),
            "the reservation is queued and waits for its reply"
        );
        let mut saturated = pin!(directory.relation(peer, Uuid::new_v4()));
        assert!(
            poll_once(saturated.as_mut()),
            "a full mailbox makes further requests wait for capacity"
        );
    }

    // Let the task run every queued turn, including the abandoned reservation.
    let _ = directory.sessions().await;
    assert_eq!(
        slot.current(),
        CallSlotState::Idle,
        "a reservation whose requester has gone must be released in its own turn"
    );
    let CallReservation::Reserved { owner } = directory.reserve_call(peer).await.unwrap() else {
        panic!("the abandoned reservation must not block a new start");
    };
    assert!(owner.is_some());
    assert!(directory.hand_off_call(peer, owner).await.unwrap());
}

#[tokio::test]
async fn start_dropped_after_its_reply_arrives_releases_the_reservation() {
    let slot = CallSlot::default();
    let directory = spawn_directory(&slot);
    let peer = SecretKey::generate().public();
    publish(&directory, peer).await;

    {
        let mut reservation = pin!(directory.reserve_call(peer));
        assert!(
            poll_once(reservation.as_mut()),
            "the reservation is queued and waits for its reply"
        );
        // Turns run in order, so the reservation's turn has replied once this returns.
        let _ = directory.sessions().await;
        assert_eq!(
            slot.current(),
            CallSlotState::PendingOutgoing,
            "the turn reserved the slot and delivered its reply"
        );
    }

    assert_eq!(
        slot.current(),
        CallSlotState::Idle,
        "a delivered reservation nobody read must be released"
    );
    let CallReservation::Reserved { owner } = directory.reserve_call(peer).await.unwrap() else {
        panic!("a retry must not see the abandoned start as in progress");
    };
    assert!(owner.is_some(), "the retry owns a fresh acquisition");
    assert!(directory.hand_off_call(peer, owner).await.unwrap());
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
    let IncomingReservation::Acquired(incoming) =
        directory.reserve_incoming(peer, accepted.id).await.unwrap()
    else {
        panic!("the current session must acquire the idle slot");
    };

    directory.close().await;
    assert_eq!(
        directory.relation(peer, accepted.id).await,
        SessionRelation::Absent
    );
    assert!(matches!(
        directory.reserve_call(peer).await.unwrap(),
        CallReservation::NoSession
    ));
    assert!(matches!(
        directory
            .admit(peer, session(), true, Default::default())
            .await,
        Admission::Stopped
    ));
    let mut pending = Some(incoming);
    directory
        .release_pending(peer, accepted.id, &mut pending)
        .await
        .unwrap();
    assert!(pending.is_none());
    assert_eq!(
        slot.current(),
        CallSlotState::Idle,
        "incoming ownership is released when no session remains"
    );

    let owner = slot
        .try_acquire_with_snapshot(CallSlotState::PendingOutgoing)
        .unwrap()
        .unwrap();
    assert!(!directory.hand_off_call(peer, Some(owner)).await.unwrap());
    assert_eq!(slot.current(), CallSlotState::Idle);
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
    let IncomingReservation::Acquired(incoming) =
        directory.reserve_incoming(peer, drained.id).await.unwrap()
    else {
        panic!("the current session must acquire the idle slot");
    };

    let sessions = directory.drain().await;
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
        directory.reserve_call(peer).await.unwrap(),
        CallReservation::NoSession
    ));

    // Cleanup from a drained session still gets an answer.
    assert!(matches!(
        directory.retire(peer, drained.id, None).await.unwrap(),
        Retirement::Done {
            still_current: false,
            pending_call_ended: false
        }
    ));
    let mut pending = Some(incoming);
    directory
        .release_pending(peer, drained.id, &mut pending)
        .await
        .unwrap();
    assert!(pending.is_none());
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
    let Retirement::WaitForCandidate(resolution) =
        directory.retire(peer, predecessor.id, None).await.unwrap()
    else {
        panic!("the predecessor waits for its candidate");
    };
    let mut waiting = pin!(resolution.completed());
    assert!(poll_once(waiting.as_mut()));

    directory.drain().await;
    tokio::time::timeout(std::time::Duration::from_secs(1), waiting)
        .await
        .expect("drain must wake the predecessor while the candidate lease is still held");
    assert!(matches!(
        directory
            .retire(peer, predecessor.id, Some(resolution.id()))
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
    let CallReservation::Wait(mut changes) = directory.reserve_call(peer).await.unwrap() else {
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
        directory.reserve_call(peer).await.unwrap(),
        CallReservation::NoSession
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
        directory.drain().await.is_empty(),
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
}
