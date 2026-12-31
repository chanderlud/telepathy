use super::{defer, directory, offer, outgoing, permit_ready, publish, start};
use crate::engine::call::slot::{CallSlotState, IncomingClaim, PromptOutcome};
use crate::engine::directory::tests::{OFFER, notice};
use crate::engine::directory::{
    CallStart, DirectoryState, IncomingReservation, Rearm, SessionRelation,
};
use crate::engine::media::devices::StagedCallInput;
use futures_util::FutureExt;
use iroh::SecretKey;

#[test]
fn start_on_an_idle_slot_acquires_and_notifies_the_session_with_its_generation() {
    let (mut directory, slot) = directory();
    let peer = SecretKey::generate().public();
    let bystander = publish(&mut directory, SecretKey::generate().public());
    let session = publish(&mut directory, peer);

    assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
    let owner = slot.snapshot();
    assert_eq!(owner.state, CallSlotState::PendingOutgoing);
    assert_eq!(owner.direct_peer, Some(peer));
    assert!(
        permit_ready(&session, &slot),
        "the turn that acquired the slot must notify the current session"
    );
    assert!(
        !permit_ready(&bystander, &slot),
        "only the called peer's session is notified"
    );

    // A permit outlives its call only as a stale one.
    assert!(matches!(
        start(&mut directory, peer),
        CallStart::InProgress(_)
    ));
    assert!(slot.end(owner.id(), None));
    session.request_start_call(owner.id());
    assert!(
        !permit_ready(&session, &slot),
        "a permit whose generation no longer holds the slot must be discarded"
    );
    assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
    assert!(
        permit_ready(&session, &slot),
        "discarding the stale permit must not swallow the next start"
    );
    assert_eq!(slot.snapshot().generation, owner.generation + 1);
}

#[test]
fn start_matching_pending_outgoing_reports_in_progress_without_a_second_permit() {
    let (mut directory, slot) = directory();
    let peer = SecretKey::generate().public();
    let session = publish(&mut directory, peer);
    let _dial = outgoing(&mut directory, peer, session.id);
    let negotiating = slot.snapshot();
    assert!(permit_ready(&session, &slot));

    assert!(matches!(
        start(&mut directory, peer),
        CallStart::InProgress(_)
    ));
    assert_eq!(slot.snapshot(), negotiating);
    assert!(
        !permit_ready(&session, &slot),
        "a negotiation already owns the call, so nothing may start a second one"
    );
}

#[tokio::test]
async fn start_matching_a_pending_offer_answers_only_that_offer() {
    let (mut directory, slot) = directory();
    let peer = SecretKey::generate().public();
    let session = publish(&mut directory, peer);
    let ring = |directory: &DirectoryState| match offer(directory, peer, session.id, OFFER) {
        IncomingReservation::Claimed(IncomingClaim::Prompting { call, outcome, .. }) => {
            (call, outcome)
        }
        _ => panic!("the offer must ask the user"),
    };
    let (call, mut outcome) = ring(&directory);

    assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
    assert_eq!(
        slot.snapshot().id(),
        call,
        "matching the offer keeps its generation"
    );
    assert!(matches!(
        (&mut outcome).now_or_never(),
        Some(Ok(PromptOutcome::Accepted))
    ));
    assert!(
        !permit_ready(&session, &slot),
        "the idle loop must not dial on a start meant for the offer"
    );
    assert!(matches!(
        start(&mut directory, peer),
        CallStart::InProgress(_)
    ));

    assert!(slot.end(slot.snapshot().id(), None));
    let (_, mut later) = ring(&directory);
    assert!(
        (&mut later).now_or_never().is_none(),
        "a start for an earlier offer must not answer a later one"
    );
    assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
    assert!(matches!(
        (&mut later).now_or_never(),
        Some(Ok(PromptOutcome::Accepted))
    ));
}

#[test]
fn start_without_a_session_or_slot_changes_nothing() {
    let (mut directory, slot) = directory();
    let peer = SecretKey::generate().public();
    assert!(matches!(start(&mut directory, peer), CallStart::NoSession));
    assert_eq!(slot.current(), CallSlotState::Idle);

    let session = publish(&mut directory, peer);
    assert!(matches!(
        directory.start_call(peer, true, &StagedCallInput::default()),
        CallStart::Cancelled
    ));
    assert_eq!(slot.current(), CallSlotState::Idle);
    assert!(!permit_ready(&session, &slot));

    let other = SecretKey::generate().public();
    publish(&mut directory, other);
    assert!(matches!(
        start(&mut directory, other),
        CallStart::Started(_)
    ));
    let busy = slot.snapshot();
    assert!(matches!(start(&mut directory, peer), CallStart::Busy));
    assert_eq!(slot.snapshot(), busy);
    assert!(!permit_ready(&session, &slot));
}

#[test]
fn start_on_a_drained_or_closed_directory_reports_no_session() {
    let (mut directory, slot) = directory();
    let peer = SecretKey::generate().public();
    let session = publish(&mut directory, peer);
    directory.drain();
    assert!(matches!(start(&mut directory, peer), CallStart::NoSession));
    assert_eq!(slot.current(), CallSlotState::Idle);
    assert!(!permit_ready(&session, &slot));

    let (mut directory, slot) = self::directory();
    let session = publish(&mut directory, peer);
    directory.close();
    assert!(matches!(start(&mut directory, peer), CallStart::NoSession));
    assert_eq!(slot.current(), CallSlotState::Idle);
    assert!(!permit_ready(&session, &slot));
}

#[test]
fn waiting_start_is_woken_by_publication() {
    let (mut directory, _slot) = directory();
    let peer = SecretKey::generate().public();
    assert!(matches!(start(&mut directory, peer), CallStart::NoSession));
    directory.begin_direct_attempt(peer);
    let CallStart::Wait(changes) = start(&mut directory, peer) else {
        panic!("a live direct attempt can still publish a session");
    };
    assert!(!changes.has_changed().unwrap());
    publish(&mut directory, peer);
    assert!(changes.has_changed().unwrap());
    assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
}

#[test]
fn a_start_waits_for_a_finished_session_to_be_replaced_or_to_go() {
    let (mut directory, slot) = directory();
    let peer = SecretKey::generate().public();
    let finished = publish(&mut directory, peer);
    let (candidate, lease) = defer(&mut directory, peer);
    finished.mark_finished();
    let CallStart::Wait(changes) = start(&mut directory, peer) else {
        panic!("a finished session cannot place a call, and the candidate can soon");
    };
    assert_eq!(slot.current(), CallSlotState::Idle);
    assert!(directory.promote(peer, &candidate, finished.id, lease.id()));
    assert!(changes.has_changed().unwrap());
    assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
    assert!(permit_ready(&candidate, &slot));
    slot.release();

    candidate.mark_finished();
    let CallStart::Wait(changes) = start(&mut directory, peer) else {
        panic!("the session has not retired yet");
    };
    drop(lease);
    directory
        .retire(peer, candidate.id, None, notice())
        .unwrap();
    assert!(changes.has_changed().unwrap());
    assert!(matches!(start(&mut directory, peer), CallStart::NoSession));
}

#[test]
fn a_start_that_waits_hears_of_a_removal_and_of_the_drain() {
    for removed in [true, false] {
        let end = |directory: &mut DirectoryState, peer| {
            if removed {
                directory.stop_peer(peer);
            } else {
                directory.drain();
            }
        };
        let peer = SecretKey::generate().public();

        // It waits for a dial to publish a session.
        let (mut directory, _slot) = directory();
        directory.begin_direct_attempt(peer);
        let CallStart::Wait(changes) = start(&mut directory, peer) else {
            panic!("the dial can still publish a session");
        };
        end(&mut directory, peer);
        assert!(changes.has_changed().unwrap());

        // It waits for a finished session to be replaced.
        let (mut directory, _slot) = self::directory();
        publish(&mut directory, peer).mark_finished();
        let CallStart::Wait(changes) = start(&mut directory, peer) else {
            panic!("a session that finishes cannot place a call");
        };
        end(&mut directory, peer);
        assert!(changes.has_changed().unwrap());
    }
}

#[test]
fn displaced_start_is_left_to_the_replacement_to_redrive() {
    let (mut directory, slot) = directory();
    let peer = SecretKey::generate().public();
    let predecessor = publish(&mut directory, peer);

    assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
    let owner = slot.snapshot();

    let replacement = publish(&mut directory, peer);
    assert!(!directory.may_place(peer, predecessor.id, owner.id()));
    assert_eq!(
        directory.relation(peer, predecessor.id),
        SessionRelation::Replaced
    );
    assert_eq!(
        directory.rearm_pending_outgoing(peer, predecessor.id),
        Rearm::NotCurrent
    );
    assert_eq!(
        directory.rearm_pending_outgoing(peer, replacement.id),
        Rearm::Notified
    );
    assert!(
        permit_ready(&replacement, &slot),
        "the re-drive carries the pending generation"
    );
    assert_eq!(slot.snapshot(), owner);
}

/// The negotiation of the call that was hung up still has to withdraw its offer. It finds
/// the call gone and leaves the next one alone.
#[test]
fn a_hang_up_frees_the_slot_for_the_next_start_at_once() {
    let (mut directory, slot) = directory();
    let peer = SecretKey::generate().public();
    let session = publish(&mut directory, peer);
    let hung_up = outgoing(&mut directory, peer, session.id);
    slot.hang_up(hung_up, |_, _| {});

    assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
    let next = slot.snapshot();
    assert_ne!(next.id(), hung_up);
    directory.settle(peer, session.id, hung_up, false, notice());

    assert_eq!(slot.snapshot(), next);
    assert!(permit_ready(&session, &slot));
}
