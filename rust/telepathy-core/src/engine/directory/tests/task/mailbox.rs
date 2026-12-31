//! Requests that wait in the mailbox or go away before their reply.

use super::{dial_permit_ready, incoming, poll_once, publish, spawn_directory, start};
use crate::engine::call::slot::{CallSlot, CallSlotState};
use crate::engine::directory::{CallStart, DIRECTORY_QUEUE_CAPACITY, REDRIVE_WINDOW};
use iroh::SecretKey;
use std::pin::pin;
use uuid::Uuid;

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
