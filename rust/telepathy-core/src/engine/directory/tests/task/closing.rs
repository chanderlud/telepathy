//! The drain, a close and a failed turn.

use super::{incoming, poll_once, publish, spawn_directory, start};
use crate::engine::call::slot::{CallSlot, CallSlotState};
use crate::engine::directory::tests::{notice, session};
use crate::engine::directory::{Admission, CallStart, Retirement, SessionRelation};
use iroh::SecretKey;
use std::future::{Future, poll_fn};
use std::pin::pin;
use std::task::Poll;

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
