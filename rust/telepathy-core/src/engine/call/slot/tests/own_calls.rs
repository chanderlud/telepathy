use super::callee::Callee;
use super::{OFFER, notice, settle_tasks};
use crate::engine::call::slot::{Activation, CallSlotState, IncomingClaim};
use crate::engine::directory::{OfferOver, REDRIVE_WINDOW};
use crate::types::CallState;
use tokio::time::advance;
use uuid::Uuid;

/// Every session that places a call sends the same offer, with the deadline from the first.
#[tokio::test(start_paused = true)]
async fn a_call_keeps_its_offer_and_the_offers_first_deadline() {
    let callee = Callee::new();
    callee.slot.start(callee.peer);
    let call = callee.slot.snapshot().id();
    let first = callee.slot.own_offer(call).unwrap();
    assert_eq!(first.deadline, None);
    let deadline = callee.slot.own_offer_deadline(call, REDRIVE_WINDOW);
    advance(REDRIVE_WINDOW / 2).await;

    let again = callee.slot.own_offer(call).unwrap();
    assert_eq!(again.id, first.id);
    assert_eq!(again.deadline, Some(deadline));
    assert_eq!(
        callee.slot.own_offer_deadline(call, REDRIVE_WINDOW),
        deadline
    );

    callee.hang_up();
    callee.slot.start(callee.peer);
    let next = callee.slot.own_offer(callee.slot.snapshot().id()).unwrap();
    assert_ne!(next.id, first.id);
    assert_eq!(next.deadline, None);
}

/// Calling the peer accepts the offers that cross the call, on every session they arrive on
/// and for as long as the call lasts. A withdrawal of one leaves the user's call alone.
#[tokio::test(start_paused = true)]
async fn the_users_own_call_accepts_a_crossing_offer_without_asking() {
    let mut callee = Callee::new();
    callee.slot.start(callee.peer);
    let own_call = callee.slot.snapshot();
    let claim = callee.offer(OFFER, Uuid::new_v4());
    assert!(matches!(claim, IncomingClaim::Crossed(_)));
    let claim = callee.offer(OFFER, Uuid::new_v4());
    assert!(matches!(claim, IncomingClaim::Crossed(_)));
    advance(2 * REDRIVE_WINDOW).await;
    let claim = callee.offer(OFFER, Uuid::new_v4());
    assert!(matches!(claim, IncomingClaim::Over(OfferOver::Expired)));
    let claim = callee.offer(OFFER + 1, Uuid::new_v4());
    assert!(matches!(claim, IncomingClaim::Crossed(_)));

    callee.slot.withdraw(callee.peer, OFFER + 1, &callee.offers);
    assert_eq!(callee.slot.snapshot(), own_call);

    let id = own_call.id();
    let session = Uuid::new_v4();
    let claim = callee.offer(OFFER + 2, session);
    assert!(matches!(claim, IncomingClaim::Crossed(_)));
    let answered = Some(OFFER + 2);
    let activation = callee.slot.activate(id, session, answered, &callee.offers);
    assert_eq!(activation, Activation::Started);
    callee.slot.settle(id, session, true, notice());
    assert!(
        callee.continues_on(OFFER + 2, Uuid::new_v4()),
        "the call that answered the offer is held like any other"
    );
    settle_tasks().await;
    assert_eq!(callee.heard.prompts_shown(), 0);
    assert_eq!(callee.ends_heard(), 0);
}

/// Until the app answers the crossing offer, the user's own call goes on. After that the
/// peer has left the running call, which is not held because nobody will send the offer
/// again.
#[tokio::test(start_paused = true)]
async fn a_withdrawal_decides_a_crossed_call_by_whether_it_was_answered() {
    for answered_first in [false, true] {
        let callee = Callee::new();
        callee.slot.start(callee.peer);
        let own_call = callee.slot.snapshot();
        let (id, session) = (own_call.id(), Uuid::new_v4());
        let own_offer = callee.slot.own_offer(id).unwrap().id;
        assert!(matches!(
            callee.offer(OFFER, session),
            IncomingClaim::Crossed(_)
        ));
        let answer = || {
            callee
                .slot
                .activate(id, session, Some(OFFER), &callee.offers)
        };
        let withdraw = || callee.slot.withdraw(callee.peer, OFFER, &callee.offers);

        if answered_first {
            assert_eq!(answer(), Activation::Started);
            withdraw();
            assert!(callee.slot.is_withdrawn(id));
            callee.slot.settle(id, session, true, notice());
            assert_eq!(callee.slot.current(), CallSlotState::Idle);
        } else {
            withdraw();
            assert_eq!(answer(), Activation::OfferWithdrawn);
            assert_eq!(callee.slot.snapshot(), own_call);
            assert_eq!(callee.slot.own_offer(id).unwrap().id, own_offer);
            assert!(callee.slot.activate_on(id, session), "the peer answers it");
        }
    }
}

/// The negotiation that placed the user's own call gave it up. With the session lost the
/// call stays for a replacement to place.
#[tokio::test(start_paused = true)]
async fn the_users_own_call_ends_when_its_negotiation_gives_it_up_on_a_live_session() {
    let mut caller = Callee::new();
    caller.slot.start(caller.peer);
    let call = caller.slot.snapshot().id();
    let session = Uuid::new_v4();

    caller.slot.settle(call, session, true, notice());
    assert_eq!(caller.slot.current(), CallSlotState::PendingOutgoing);
    assert_eq!(caller.ends_heard(), 0);

    caller.slot.settle(call, session, false, notice());
    assert_eq!(caller.slot.current(), CallSlotState::Idle);
    let states = caller.heard.call_states();
    assert!(
        matches!(states.as_slice(), [CallState::CallEnded(message, false)] if *message == notice().0),
        "{states:?}"
    );
}
