//! Who gets the slot, and what an id or a lease of one owner does to the next.

use super::callee::Callee;
use super::{OFFER, TICK, notice, peer};
use crate::engine::call::slot::{
    CallId, CallSlot, CallSlotLease, CallSlotState, Exclusive, IncomingClaim, StartedCall,
};
use crate::engine::directory::{OfferOver, REDRIVE_WINDOW};
use futures_util::poll;
use std::pin::pin;
use std::time::Duration;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
use tokio::time::advance;
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

/// Who gets the slot. An idle slot takes any call. A pending one is matched only by a direct
/// call with the same peer, under the same id, and nothing takes over any other call.
#[tokio::test(start_paused = true)]
async fn a_start_and_an_offer_get_only_a_free_slot_or_one_pending_with_the_peer() {
    type Holder = fn(&Callee);
    let idle: Holder = |_| {};
    let dialing: Holder = |callee| {
        assert!(matches!(
            callee.slot.start(callee.peer),
            StartedCall::Placed(_)
        ));
    };
    let ringing: Holder = |callee| {
        // Dropping the negotiation leaves the prompt open.
        callee.ring(OFFER + 1);
    };
    let other_peer: Holder = |callee| {
        assert!(matches!(callee.slot.start(peer()), StartedCall::Placed(_)));
    };
    let active: Holder = |callee| {
        dialing_then_active(callee);
    };
    fn dialing_then_active(callee: &Callee) {
        callee.slot.start(callee.peer);
        let id = callee.slot.snapshot().id();
        assert!(callee.slot.activate_on(id, Uuid::new_v4()));
    }
    let room: Holder = |callee| {
        assert!(callee.slot.try_acquire(CallSlotState::RoomCall, None));
    };
    let audio_test: Holder = |callee| {
        assert!(callee.slot.try_acquire(CallSlotState::AudioTest, None));
    };

    let placed = CallSlotState::PendingOutgoing;
    let rings = CallSlotState::PendingIncoming;
    let held = CallSlotState::AwaitingRedrive;
    for (name, holder, started, offered) in [
        ("idle", idle, Some(placed), Some(rings)),
        ("dialing", dialing, Some(placed), Some(placed)),
        // Accepting while no session waits for the answer holds the call.
        ("ringing", ringing, Some(held), Some(rings)),
        ("other peer", other_peer, None, None),
        ("active", active, None, None),
        ("room", room, None, None),
        ("audio test", audio_test, None, None),
    ] {
        let callee = Callee::new();
        holder(&callee);
        let before = callee.slot.snapshot();
        let start = callee.slot.start(callee.peer);
        let after = callee.slot.snapshot();
        assert_eq!(start != StartedCall::Busy, started.is_some(), "{name}");
        assert_eq!(after.state, started.unwrap_or(before.state), "{name}");
        if name != "idle" {
            assert_eq!(
                after.generation, before.generation,
                "{name}: a match keeps the id"
            );
        }

        let callee = Callee::new();
        holder(&callee);
        let before = callee.slot.snapshot();
        let claim = callee.offer(OFFER, Uuid::new_v4());
        let after = callee.slot.snapshot();
        match (claim, offered) {
            (IncomingClaim::Prompting { call, .. }, Some(state)) => {
                assert_eq!(after.state, state, "{name}");
                assert_eq!(after.direct_peer, Some(callee.peer), "{name}");
                assert_eq!(call, after.id(), "{name}");
            }
            (IncomingClaim::Crossed(call), Some(CallSlotState::PendingOutgoing)) => {
                assert_eq!(call, after.id());
            }
            (IncomingClaim::Busy { owner, .. }, None) => assert_eq!(owner, after, "{name}"),
            _ => panic!("{name}: unexpected claim"),
        }
        if offered.is_none() || name == "dialing" {
            assert_eq!(after, before, "{name}");
        }
    }
}

/// An id outlives its call. It must reach nothing of the next one, however alike the two are.
#[test]
fn nothing_issued_for_one_call_ends_or_activates_another() {
    let first_peer = peer();
    let session = Uuid::new_v4();
    for (state, peer) in [
        (CallSlotState::PendingOutgoing, Some(first_peer)),
        (CallSlotState::ActiveDirect, Some(first_peer)),
        (CallSlotState::RoomCall, None),
    ] {
        for (next_state, next_peer) in [
            (state, peer),
            (CallSlotState::PendingOutgoing, Some(self::peer())),
            (CallSlotState::ActiveDirect, Some(self::peer())),
            (CallSlotState::RoomCall, None),
        ] {
            let slot = CallSlot::default();
            assert!(slot.try_acquire(state, peer));
            let first = slot.snapshot().id();
            assert!(
                !slot.try_acquire(next_state, next_peer),
                "the slot is taken"
            );
            assert!(slot.end(first, None));
            assert_eq!(slot.snapshot().direct_peer, None);
            assert!(slot.try_acquire(next_state, next_peer));
            let next = slot.snapshot();
            assert_ne!(first, next.id());

            assert!(!slot.end(first, Some(notice())));
            assert!(!slot.activate_on(first, session));
            assert!(!slot.report_connected(first));
            slot.hang_up(first, |_, _| panic!("the call is over"));
            slot.settle(first, session, false, notice());

            assert_eq!(slot.snapshot(), next);
            assert!(slot.end(next.id(), None));
        }
    }
}

/// An offer that ended while its negotiation was on the way to the slot gets nothing, however
/// it ended. The user's own call to the peer goes on.
#[tokio::test(start_paused = true)]
async fn an_offer_that_is_over_claims_nothing() {
    type End = fn(&Callee);
    let withdrawn: End = |callee| callee.offers.withdraw(callee.peer, OFFER);
    let declined: End = |callee| callee.offers.declined(callee.peer, OFFER);
    let nothing: End = |_| {};
    for (end, waited, over) in [
        (withdrawn, Duration::ZERO, OfferOver::Withdrawn),
        (declined, Duration::ZERO, OfferOver::Declined),
        (nothing, REDRIVE_WINDOW, OfferOver::Expired),
    ] {
        for dialing in [false, true] {
            let callee = Callee::new();
            if dialing {
                callee.slot.start(callee.peer);
            }
            let before = callee.slot.snapshot();
            callee.offers.receive(callee.peer, OFFER);
            end(&callee);
            advance(waited).await;

            let claim = callee.offer(OFFER, Uuid::new_v4());

            assert!(matches!(claim, IncomingClaim::Over(found) if found == over));
            assert_eq!(callee.slot.snapshot(), before);
        }
    }
}

#[test]
fn a_lease_holds_the_slot_until_it_is_dropped_and_frees_no_later_owner() {
    let slot = CallSlot::default();
    let lease = CallSlotLease::acquire(&slot, Exclusive::AudioTest).expect("the slot is idle");
    assert_eq!(slot.current(), CallSlotState::AudioTest);
    assert!(slot.is_current(lease.id()));
    assert!(CallSlotLease::acquire(&slot, Exclusive::Room).is_none());
    drop(lease);
    assert_eq!(slot.current(), CallSlotState::Idle);

    let lease = CallSlotLease::acquire(&slot, Exclusive::IdentitySwitch).expect("idle again");
    assert_eq!(slot.current(), CallSlotState::IdentitySwitch);
    slot.release();
    assert!(slot.try_acquire(CallSlotState::RoomCall, None));
    drop(lease);
    assert_eq!(slot.current(), CallSlotState::RoomCall);
}

#[tokio::test]
async fn a_wait_for_release_ends_with_the_call_or_the_next_one() {
    let slot = CallSlot::default();
    assert!(slot.try_acquire(CallSlotState::ActiveDirect, Some(peer())));
    let owner = slot.snapshot();
    let waiter = {
        let slot = slot.clone();
        tokio::spawn(async move { slot.wait_for_release(owner).await })
    };
    tokio::task::yield_now().await;
    assert!(!waiter.is_finished());

    slot.release();
    assert!(slot.try_acquire(CallSlotState::ActiveDirect, owner.direct_peer));

    waiter.await.unwrap();

    // The peer replaced the offer that rings.
    let (callee, first) = Callee::ringing();
    let mut released = pin!(callee.slot.wait_until_over(first.call));
    assert!(poll!(&mut released).is_pending());
    callee.ring(OFFER + 1);
    assert!(poll!(&mut released).is_ready());
}

#[tokio::test(start_paused = true)]
async fn observations_name_the_call_and_the_moment_they_were_made_for() {
    let slot = CallSlot::default();
    assert!(!slot.can_carry_acceptance(peer(), OFFER, Uuid::new_v4()));
    assert!(slot.try_acquire(CallSlotState::ActiveDirect, Some(peer())));
    let owner = slot.snapshot();
    assert!(slot.is_current(owner.id()));
    assert!(!slot.is_current(CallId(owner.generation + 1)));

    let mut changed = pin!(slot.wait_for_change(owner));
    assert!(poll!(&mut changed).is_pending());
    slot.release();
    assert!(poll!(&mut changed).is_ready());
    assert!(!slot.is_current(owner.id()));
    assert!(poll!(pin!(slot.wait_for_change(owner))).is_ready());

    // An offer's deadline is one window after its first write, also for a call that is over.
    let peer = peer();
    slot.start(peer);
    let call = slot.snapshot().id();
    slot.own_offer(call).unwrap();
    let written = Instant::now();
    assert_eq!(
        slot.own_offer_deadline(call, REDRIVE_WINDOW),
        written + REDRIVE_WINDOW
    );
    advance(TICK).await;
    assert_eq!(
        slot.own_offer_deadline(call, REDRIVE_WINDOW),
        written + REDRIVE_WINDOW
    );
    slot.hang_up(call, |_, _| {});
    assert_eq!(
        slot.own_offer_deadline(call, REDRIVE_WINDOW),
        Instant::now() + REDRIVE_WINDOW
    );
}
