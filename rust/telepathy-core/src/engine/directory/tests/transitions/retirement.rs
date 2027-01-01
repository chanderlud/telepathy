use super::{defer, directory, directory_heard_by, incoming, outgoing, publish, start};
use crate::engine::call::slot::CallSlotState;
use crate::engine::directory::tests::{OFFER, notice};
use crate::engine::directory::{CallStart, Replacement, Retirement, SessionRelation};
use crate::engine::frontend_events::FrontendEvents;
use crate::types::CallState;
use iroh::SecretKey;

/// The caller is moving its offer to another session, which may still come.
#[tokio::test]
async fn retirement_leaves_a_ringing_call_to_the_callers_next_session() {
    let (mut directory, slot) = directory();
    let peer = SecretKey::generate().public();
    let session = publish(&mut directory, peer);
    let call = incoming(&directory, peer, session.id);
    let owner = slot.snapshot();

    assert!(matches!(
        directory.retire(peer, session.id, None, notice()).unwrap(),
        Retirement::Done {
            still_current: true
        }
    ));
    assert_eq!(slot.snapshot(), owner);

    // A negotiation that fails once its session is gone has no successor to leave it to.
    assert_eq!(
        directory.relation(peer, session.id),
        SessionRelation::Absent
    );
    directory.end_ringing(peer, session.id, call);
    assert_eq!(slot.current(), CallSlotState::Idle);
}

/// The session's loop had ended, and it had not marked itself finished yet.
#[test]
fn retirement_reports_a_call_the_session_never_placed() {
    for hung_up in [false, true] {
        let (events, mut heard) = FrontendEvents::recorded();
        let (mut directory, slot) = directory_heard_by(events);
        let peer = SecretKey::generate().public();
        let session = publish(&mut directory, peer);
        assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
        if hung_up {
            slot.hang_up(slot.snapshot().id(), |_, _| {});
        }

        let retirement = directory.retire(peer, session.id, None, notice()).unwrap();

        assert!(matches!(
            retirement,
            Retirement::Done {
                still_current: true
            }
        ));
        assert_eq!(heard.call_states().is_empty(), hung_up);
        assert_eq!(slot.current(), CallSlotState::Idle);
    }
}

#[tokio::test]
async fn retirement_waits_for_an_aborted_candidate_and_ends_its_call_once() {
    let (events, mut heard) = FrontendEvents::recorded();
    let (mut directory, slot) = directory_heard_by(events);
    let peer = SecretKey::generate().public();
    let predecessor = publish(&mut directory, peer);
    let _pending = outgoing(&mut directory, peer, predecessor.id);
    let (_candidate, lease) = defer(&mut directory, peer);
    assert!(matches!(
        directory.replacement_for(peer, predecessor.id, true),
        Replacement::Candidate
    ));

    let Retirement::WaitForCandidate(resolution) = directory
        .retire(peer, predecessor.id, None, notice())
        .unwrap()
    else {
        panic!("the predecessor must wait for its candidate");
    };
    drop(lease);
    resolution.completed().await;
    assert!(matches!(
        directory
            .retire(peer, predecessor.id, Some(resolution.id()), notice())
            .unwrap(),
        Retirement::Done {
            still_current: true
        }
    ));
    assert_eq!(slot.current(), CallSlotState::Idle);
    assert!(matches!(
        directory
            .retire(peer, predecessor.id, None, notice())
            .unwrap(),
        Retirement::Done {
            still_current: false
        }
    ));
    let states = heard.call_states();
    assert!(
        matches!(states[..], [CallState::CallEnded(..)]),
        "{states:?}"
    );
}

#[tokio::test]
async fn stale_retirement_leaves_the_replacement_untouched() {
    let (mut directory, slot) = directory();
    let peer = SecretKey::generate().public();
    let stale = publish(&mut directory, peer);
    let replacement = publish(&mut directory, peer);
    let _pending = incoming(&directory, peer, replacement.id);
    let owner = slot.snapshot();

    assert!(matches!(
        directory.retire(peer, stale.id, None, notice()).unwrap(),
        Retirement::Done {
            still_current: false
        }
    ));
    assert_eq!(slot.snapshot(), owner);
    assert_eq!(
        directory.relation(peer, replacement.id),
        SessionRelation::Current
    );
}

#[tokio::test]
async fn drain_signals_sessions_wakes_predecessors_and_clears_pending_ownership() {
    let (events, mut heard) = FrontendEvents::recorded();
    let (mut directory, slot) = directory_heard_by(events);
    let peer = SecretKey::generate().public();
    let other = SecretKey::generate().public();
    let predecessor = publish(&mut directory, peer);
    let bystander = publish(&mut directory, other);
    let (_candidate, lease) = defer(&mut directory, peer);
    let resolution = match directory
        .retire(peer, predecessor.id, None, notice())
        .unwrap()
    {
        Retirement::WaitForCandidate(resolution) => resolution,
        _ => panic!("the predecessor must wait for its candidate"),
    };
    let _pending = outgoing(&mut directory, peer, predecessor.id);
    directory.begin_direct_attempt(other);

    let drained = directory.drain();
    assert_eq!(drained.len(), 2);
    assert_eq!(
        heard.call_states().len(),
        1,
        "the user hears that the call is over"
    );
    assert!(predecessor.stop_session.is_cancelled());
    assert!(bystander.stop_session.is_cancelled());
    assert_eq!(slot.current(), CallSlotState::Idle);
    assert!(directory.candidates.is_cancelled(peer, lease.id()));
    // The waiting predecessor wakes without the lease being dropped.
    resolution.completed().await;
    assert!(matches!(
        directory
            .retire(peer, predecessor.id, Some(resolution.id()), notice())
            .unwrap(),
        Retirement::Done {
            still_current: false,
            ..
        }
    ));
    assert!(matches!(start(&mut directory, other), CallStart::NoSession));

    let active = slot.try_acquire(CallSlotState::ActiveDirect, Some(peer));
    assert!(active);
    directory.drain();
    assert_eq!(
        slot.current(),
        CallSlotState::ActiveDirect,
        "the active call's controller keeps its own lease"
    );
}

#[test]
fn a_removed_contact_takes_its_waiting_connection_with_it() {
    let (mut directory, _slot) = directory();
    let [removed, kept] = [(); 2].map(|()| SecretKey::generate().public());
    let session = publish(&mut directory, removed);
    publish(&mut directory, kept);
    let (candidate, lease) = defer(&mut directory, removed);
    let (_other, other_lease) = defer(&mut directory, kept);
    directory.begin_direct_attempt(removed);

    assert_eq!(directory.stop_peer(removed).unwrap().id, session.id);

    assert!(lease.is_cancelled());
    assert!(!directory.promote(removed, &candidate, session.id, lease.id()));
    assert!(!other_lease.is_cancelled(), "another contact keeps its own");
    assert!(matches!(
        start(&mut directory, removed),
        CallStart::NoSession
    ));
}

#[test]
fn a_removed_contact_starts_without_its_prompt_pause() {
    let (mut directory, _slot) = directory();
    let peer = SecretKey::generate().public();
    let other = SecretKey::generate().public();
    for declined in [peer, other] {
        assert!(directory.incoming_offers.may_prompt(declined));
        directory.incoming_offers.declined(declined, OFFER);
        assert!(!directory.incoming_offers.may_prompt(declined));
    }

    directory.stop_peer(peer);

    assert!(directory.incoming_offers.may_prompt(peer));
    let offer = directory.incoming_offers.receive(peer, OFFER);
    assert_eq!(offer.over(offer.deadline), None);
    assert!(!directory.incoming_offers.may_prompt(other));
}
