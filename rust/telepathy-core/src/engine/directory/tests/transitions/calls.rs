use super::{defer, directory, directory_heard_by, incoming, offer, outgoing, publish, start};
use crate::engine::call::slot::{Activation, CallSlotState, IncomingClaim};
use crate::engine::directory::tests::{OFFER, notice};
use crate::engine::directory::{CallStart, IncomingReservation, SessionRelation};
use crate::engine::frontend_events::FrontendEvents;
use iroh::SecretKey;
use tokio::time::Instant;

/// SESS-02: a re-driven offer takes a held call over with the user's acceptance or
/// leaves it held, also around the moment the acceptance expires.
#[tokio::test]
async fn sess_02_a_held_call_never_resumes_without_its_acceptance() {
    use std::time::Duration;

    const ATTEMPTS: u64 = 40_000;
    // Every attempt spins until its moment, which a busy machine can take long to reach.
    const TIME_BUDGET: Duration = Duration::from_secs(30);
    let started = std::time::Instant::now();
    let (mut carried, mut expired, mut resumed_without_consent) = (0, 0, 0);
    let mut first = None;
    for attempt in 0..ATTEMPTS {
        if started.elapsed() > TIME_BUDGET {
            break;
        }
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let lost = publish(&mut directory, peer);
        // Its negotiation is gone, so accepting the offer holds the call.
        incoming(&directory, peer, lost.id);
        assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
        let replacement = publish(&mut directory, peer);
        assert_eq!(slot.current(), CallSlotState::AwaitingRedrive);
        let until = slot.shorten_acceptance(Duration::from_micros(150));
        let redrive_at = until - Duration::from_nanos(50 * (attempt % 100));
        while Instant::now() < redrive_at {
            std::hint::spin_loop();
        }

        match offer(&directory, peer, replacement.id, OFFER) {
            IncomingReservation::Claimed(IncomingClaim::Accepted(_)) => carried += 1,
            IncomingReservation::Claimed(IncomingClaim::Prompting { .. }) => {
                resumed_without_consent += 1;
                first.get_or_insert(slot.current());
            }
            IncomingReservation::Claimed(_) => expired += 1,
            IncomingReservation::Stale { .. } => panic!("the replacement is current"),
        }
        if attempt % 500 == 0 {
            tokio::task::yield_now().await;
        }
    }
    println!(
        "PROBE held call re-driven within 5 us of expiry: {carried} carried, {expired} \
         expired, {resumed_without_consent} resumed without the acceptance; first \
         slot: {first:?}"
    );
    assert_eq!(
        resumed_without_consent, 0,
        "a held call resumed without its acceptance, so the user is asked again"
    );
}

#[test]
fn current_session_releases_exactly_its_own_generation() {
    let (mut directory, slot) = directory();
    let peer = SecretKey::generate().public();
    let current = publish(&mut directory, peer);

    let first = outgoing(&mut directory, peer, current.id);
    assert!(slot.end(slot.snapshot().id(), None));
    let second = outgoing(&mut directory, peer, current.id);
    let second_owner = slot.snapshot();
    assert_ne!(first, second);

    directory.settle(peer, current.id, first, false, notice());

    assert_eq!(
        slot.snapshot(),
        second_owner,
        "a stale completion after the peer reacquired the slot must leave the new generation"
    );
}

#[tokio::test]
async fn replaced_session_never_releases_its_successors_pending_call() {
    let (mut directory, slot) = directory();
    let peer = SecretKey::generate().public();
    let predecessor = publish(&mut directory, peer);
    let pending = incoming(&directory, peer, predecessor.id);
    let owner = slot.snapshot();

    let replacement = publish(&mut directory, peer);
    assert_eq!(
        directory.relation(peer, predecessor.id),
        SessionRelation::Replaced
    );
    directory.settle(peer, predecessor.id, pending, false, notice());
    assert_eq!(slot.snapshot(), owner);

    // A hang-up on the old prompt ends only the captured call, so a newer call for the
    // same peer survives it.
    assert!(slot.end(owner.id(), None));
    let _newer = incoming(&directory, peer, replacement.id);
    let newer = slot.snapshot();
    assert!(!slot.end(pending, None));
    assert_eq!(slot.snapshot(), newer);
}

/// SESS-08: a start permit, an acceptance and an activation name the call they were
/// issued for, so none of them reaches a later call with the same peer.
#[tokio::test]
async fn nothing_issued_for_an_earlier_call_reaches_the_next_one_with_the_peer() {
    let (mut directory, slot) = directory();
    let peer = SecretKey::generate().public();
    let session = publish(&mut directory, peer);
    let first = outgoing(&mut directory, peer, session.id);
    let first_owner = slot.snapshot();
    assert!(slot.end(first_owner.id(), None));
    let _second = incoming(&directory, peer, session.id);
    let second_owner = slot.snapshot();

    assert!(!directory.may_place(peer, session.id, first));
    assert_eq!(
        directory.activate_call(peer, session.id, first, None),
        Activation::CallOver
    );
    directory.settle(peer, session.id, first, false, notice());

    assert_eq!(slot.snapshot(), second_owner);
}

#[test]
fn stale_session_neither_acquires_nor_answers_busy() {
    let (mut directory, slot) = directory();
    let peer = SecretKey::generate().public();
    let stale = publish(&mut directory, peer);
    let replacement = publish(&mut directory, peer);

    assert!(matches!(
        offer(&directory, peer, stale.id, OFFER),
        IncomingReservation::Stale { absent: false }
    ));
    assert_eq!(slot.current(), CallSlotState::Idle);

    assert_eq!(directory.stop_peer(peer).unwrap().id, replacement.id);
    assert!(matches!(
        offer(&directory, peer, stale.id, OFFER),
        IncomingReservation::Stale { absent: true }
    ));
}

/// The replacement may already answer the same pending call.
#[tokio::test]
async fn a_replaced_session_cannot_activate_the_pending_call() {
    let (mut directory, slot) = directory();
    let peer = SecretKey::generate().public();
    let predecessor = publish(&mut directory, peer);
    let call = outgoing(&mut directory, peer, predecessor.id);
    let owner = slot.snapshot();
    let replacement = publish(&mut directory, peer);

    assert_eq!(
        directory.activate_call(peer, predecessor.id, call, None),
        Activation::CallOver
    );
    assert_eq!(slot.snapshot(), owner);
    assert_eq!(
        directory.activate_call(peer, replacement.id, call, None),
        Activation::Started
    );
    let active = slot.snapshot();
    assert_eq!(active.state, CallSlotState::ActiveDirect);
    assert_eq!(active.id(), call);
}

#[test]
fn the_users_own_call_is_settled_by_any_session_but_a_replaced_one() {
    let (mut directory, slot) = directory();
    let peer = SecretKey::generate().public();
    let replaced = publish(&mut directory, peer);
    let call = outgoing(&mut directory, peer, replaced.id);
    let current = publish(&mut directory, peer);
    directory.settle(peer, replaced.id, call, false, notice());
    assert_eq!(slot.current(), CallSlotState::PendingOutgoing);
    directory.settle(peer, current.id, call, false, notice());
    assert_eq!(slot.current(), CallSlotState::Idle);

    // The session is gone and nothing took its place.
    let call = outgoing(&mut directory, peer, current.id);
    directory.sessions.remove(&peer);
    directory.settle(peer, current.id, call, false, notice());
    assert_eq!(slot.current(), CallSlotState::Idle);
}

/// The user hung up during the wait for a replacement session.
#[test]
fn a_session_error_does_not_report_a_call_the_user_hung_up_on() {
    let (events, mut heard) = FrontendEvents::recorded();
    let (mut directory, slot) = directory_heard_by(events);
    let peer = SecretKey::generate().public();
    let session = publish(&mut directory, peer);
    let _pending = outgoing(&mut directory, peer, session.id);
    slot.hang_up(slot.snapshot().id(), |_, _| {});

    directory.end_call_on_session_error(peer, session.id, notice());

    assert!(heard.call_states().is_empty());
    assert_eq!(slot.current(), CallSlotState::Idle);
}

#[test]
fn session_error_defers_a_pending_call_to_a_candidate_that_can_redrive_it() {
    let (events, mut heard) = FrontendEvents::recorded();
    let (mut directory, slot) = directory_heard_by(events);
    let peer = SecretKey::generate().public();
    let session = publish(&mut directory, peer);
    let _pending = outgoing(&mut directory, peer, session.id);
    let (_candidate, lease) = defer(&mut directory, peer);
    directory.end_call_on_session_error(peer, session.id, notice());
    assert_eq!(slot.current(), CallSlotState::PendingOutgoing);

    drop(lease);
    let stale = session;
    let session = publish(&mut directory, peer);
    directory.end_call_on_session_error(peer, stale.id, notice());
    assert_eq!(
        slot.current(),
        CallSlotState::PendingOutgoing,
        "a replaced session never ends its successor's call"
    );
    assert!(heard.call_states().is_empty());

    directory.end_call_on_session_error(peer, session.id, notice());
    assert_eq!(slot.current(), CallSlotState::Idle);
    assert_eq!(heard.call_states().len(), 1);
}

/// The peer's offer crossed the user's own call on two sessions. The replaced one can
/// reach its answer last, and takes neither the call nor the consent from the other.
#[tokio::test]
async fn only_the_current_session_answers_an_offer_that_crossed_the_users_own_call() {
    let (mut directory, slot) = directory();
    let peer = SecretKey::generate().public();
    let replaced = publish(&mut directory, peer);
    assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
    let call = slot.snapshot().id();
    let current = publish(&mut directory, peer);
    assert!(matches!(
        offer(&directory, peer, current.id, OFFER),
        IncomingReservation::Claimed(IncomingClaim::Crossed(_))
    ));

    assert_eq!(
        directory.activate_call(peer, replaced.id, call, Some(OFFER)),
        Activation::CallOver
    );
    assert_eq!(
        directory.activate_call(peer, current.id, call, Some(OFFER)),
        Activation::Started
    );
    assert_eq!(
        directory.activate_call(peer, replaced.id, call, Some(OFFER)),
        Activation::CallOver
    );

    directory.settle(peer, current.id, call, true, notice());
    assert_eq!(slot.current(), CallSlotState::AwaitingRedrive);
}

/// The peer's offer crossed the user's own call, which answered it.
#[tokio::test]
async fn the_answer_to_a_crossed_offer_ends_with_the_users_own_call() {
    for hung_up in [false, true] {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let session = publish(&mut directory, peer);
        assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
        assert!(matches!(
            offer(&directory, peer, session.id, OFFER),
            IncomingReservation::Claimed(IncomingClaim::Crossed(_))
        ));
        let replacement = publish(&mut directory, peer);
        if hung_up {
            assert!(slot.end(slot.snapshot().id(), None));
        }

        let redriven = offer(&directory, peer, replacement.id, OFFER);

        assert_eq!(
            matches!(
                redriven,
                IncomingReservation::Claimed(IncomingClaim::Crossed(_))
            ),
            !hung_up
        );
    }
}
