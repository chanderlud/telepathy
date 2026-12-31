use super::callee::Callee;
use super::{OFFER, TICK, notice, peer, settle_tasks};
use crate::engine::call::slot::{CallSlot, CallSlotState, StartedCall};
use crate::engine::directory::REDRIVE_WINDOW;
use crate::engine::frontend_events::FrontendEvents;
use crate::types::CallState;
use std::sync::{Arc, Barrier};
use std::time::Duration;
use tokio::time::sleep;
use uuid::Uuid;

/// The call moved to another session. The one that had it can neither start, end nor hold it.
#[tokio::test(start_paused = true)]
async fn only_the_session_that_carries_a_call_settles_it() {
    let (callee, lost, call) = Callee::accepted().await;
    let replacement = Uuid::new_v4();
    assert!(callee.continues_on(OFFER, replacement));
    for session_lost in [true, false] {
        callee.slot.settle(call, lost, session_lost, notice());
        assert_eq!(callee.slot.current(), CallSlotState::PendingIncoming);
    }

    assert!(!callee.slot.activate_on(call, lost));
    assert!(callee.slot.activate_on(call, replacement));
    for session_lost in [true, false] {
        callee.slot.settle(call, lost, session_lost, notice());
        assert_eq!(callee.slot.current(), CallSlotState::ActiveDirect);
    }

    callee.slot.settle(call, replacement, true, notice());
    assert_eq!(callee.slot.current(), CallSlotState::AwaitingRedrive);
    assert!(!callee.slot.report_connected(call), "no controller runs it");

    // Nothing sends the user's own offer again once it was answered.
    let mut caller = Callee::new();
    caller.slot.start(caller.peer);
    let call = caller.slot.snapshot().id();
    assert!(caller.slot.activate_on(call, replacement));
    caller.slot.settle(call, replacement, true, notice());
    assert_eq!(caller.slot.current(), CallSlotState::Idle);
    assert_eq!(caller.ends_heard(), 1);
}

/// A hang-up ends every call at once except the one a controller still has to stop, and the
/// frontend hears nothing of it either way.
#[tokio::test(start_paused = true)]
async fn a_hang_up_frees_the_slot_unless_a_controller_runs_the_call() {
    let mut callee = Callee::new();
    callee.slot.start(callee.peer);
    let call = callee.slot.snapshot().id();
    let offer = callee.slot.own_offer(call).unwrap();
    // The peer never heard of an offer that no session sent.
    callee
        .slot
        .hang_up(call, |_, _| panic!("nothing to withdraw"));
    assert!(!callee.slot.sending_own_offer(call));

    callee.slot.start(callee.peer);
    let unsent = offer;
    let call = callee.slot.snapshot().id();
    let offer = callee.slot.own_offer(call).unwrap();
    assert_ne!(offer.id, unsent.id);
    assert!(callee.slot.sending_own_offer(call));
    let mut withdrawn = None;
    callee
        .slot
        .hang_up(call, |peer, offer_id| withdrawn = Some((peer, offer_id)));
    assert_eq!(withdrawn, Some((callee.peer, offer.id)));
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert!(callee.slot.own_offer(call).is_none());
    assert!(!callee.slot.activate_on(call, Uuid::new_v4()));
    let started = callee.slot.start(callee.peer);
    assert!(matches!(started, StartedCall::Placed(next) if next != call));
    callee.slot.release();

    let (mut connecting, session, call) = Callee::accepted().await;
    connecting.hang_up();
    assert_eq!(connecting.slot.current(), CallSlotState::Idle);
    assert!(!connecting.slot.activate_on(call, session));
    assert_eq!(connecting.ends_heard(), 0);

    let (mut active, session, call) = Callee::accepted().await;
    assert!(active.slot.activate_on(call, session));
    active.hang_up();
    assert_eq!(active.slot.current(), CallSlotState::ActiveDirect);
    active.slot.hang_up_requested(call).await;
    assert!(!active.slot.report_connected(call));
    assert!(!active.continues_on(OFFER, Uuid::new_v4()));
    active.slot.settle(call, session, true, notice());
    assert_eq!(active.slot.current(), CallSlotState::Idle);
    assert_eq!(active.ends_heard(), 0);
    assert_eq!(callee.ends_heard(), 0);
}

/// What the owner of nothing ends when a contact is removed, the iteration drains or a session
/// retires. The frontend hears of the user's own call. A prompt closes by itself.
#[tokio::test(start_paused = true)]
async fn a_call_nobody_answered_ends_without_its_session() {
    let mut callee = Callee::new();
    callee.slot.start(callee.peer);
    callee.slot.abandon(Some(peer()));
    callee.slot.end_own_call(peer(), notice());
    assert_eq!(callee.slot.current(), CallSlotState::PendingOutgoing);
    callee.slot.end_own_call(callee.peer, notice());
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert_eq!(callee.ends_heard(), 1);

    let (mut callee, ringing) = Callee::ringing();
    settle_tasks().await;
    callee.slot.end_own_call(callee.peer, notice());
    assert_eq!(callee.slot.current(), CallSlotState::PendingIncoming);
    callee.slot.abandon(Some(callee.peer));
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert!(ringing.outcome.await.is_err());
    settle_tasks().await;
    assert!(callee.heard.is_closed(ringing.call));
    assert_eq!(callee.ends_heard(), 0);

    for state in [
        CallSlotState::Idle,
        CallSlotState::ActiveDirect,
        CallSlotState::RoomCall,
        CallSlotState::AudioTest,
    ] {
        let slot = CallSlot::default();
        if state != CallSlotState::Idle {
            assert!(slot.try_acquire(state, Some(peer())));
        }
        let owner = slot.snapshot();
        slot.abandon(None);
        slot.end_ringing(peer(), None);
        assert_eq!(slot.current(), state);
        assert_eq!(slot.snapshot().generation, owner.generation);
    }
}

/// The frontend cannot tell which call a state belongs to. A call that waits for the slot
/// connects as soon as it is free, and the end of the call before it must come first.
#[tokio::test(flavor = "multi_thread")]
async fn a_calls_end_is_heard_before_anything_of_the_next_call() {
    const ROUNDS: usize = 20_000;
    // A round needs two threads at once, which a busy machine can take long to run.
    const TIME_BUDGET: Duration = Duration::from_secs(20);
    let (events, mut heard) = FrontendEvents::recorded();
    let slot = CallSlot::new(events);
    let peer = peer();
    let started = std::time::Instant::now();
    let mut rounds = 0;
    while rounds < ROUNDS && started.elapsed() < TIME_BUDGET {
        rounds += 1;
        slot.try_acquire(CallSlotState::ActiveDirect, Some(peer));
        let first = slot.snapshot().id();
        let start = Arc::new(Barrier::new(2));
        let next = {
            let (slot, start) = (slot.clone(), Arc::clone(&start));
            tokio::task::spawn_blocking(move || {
                start.wait();
                while !slot.try_acquire(CallSlotState::ActiveDirect, Some(peer)) {
                    std::hint::spin_loop();
                }
                slot.report_connected(slot.snapshot().id());
            })
        };
        start.wait();
        assert!(slot.end(first, Some(notice())));
        next.await.unwrap();
        slot.release();
    }

    let states = heard.call_states();
    assert_eq!(states.len(), 2 * rounds);
    let out_of_order = states
        .chunks(2)
        .filter(|round| !matches!(round, [CallState::CallEnded(..), CallState::Connected]))
        .count();
    assert_eq!(out_of_order, 0, "of {rounds} rounds");
}

/// A goodbye names no offer, so the session that reads it says which offer its caller left.
/// Only a call that waits for that offer ends.
#[tokio::test(start_paused = true)]
async fn a_caller_that_left_ends_only_the_call_that_waits_for_its_offer() {
    let (mut callee, ringing) = Callee::ringing();
    settle_tasks().await;
    callee.slot.caller_left(callee.peer, OFFER + 1);
    callee.slot.caller_left(peer(), OFFER);
    assert_eq!(callee.slot.current(), CallSlotState::PendingIncoming);
    callee.slot.caller_left(callee.peer, OFFER);
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert!(ringing.outcome.await.is_err());
    assert!(callee.heard.is_closed(ringing.call));
    assert_eq!(callee.ends_heard(), 0);

    let (mut callee, ..) = Callee::accepted().await;
    callee.slot.caller_left(callee.peer, OFFER + 1);
    callee.slot.withdraw(callee.peer, OFFER + 1, &callee.offers);
    assert_eq!(callee.slot.current(), CallSlotState::PendingIncoming);
    callee.slot.caller_left(callee.peer, OFFER);
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    let states = callee.heard.call_states();
    assert!(
        matches!(states.as_slice(), [CallState::CallEnded(message, true)] if message.is_empty()),
        "{states:?}"
    );

    // A controller ends an active call itself, but nothing re-drives it any more.
    let (mut callee, session, owner) = Callee::accepted().await;
    assert!(callee.slot.activate_on(owner, session));
    callee.slot.caller_left(callee.peer, OFFER);
    assert_eq!(callee.slot.current(), CallSlotState::ActiveDirect);
    callee.slot.settle(owner, session, true, notice());
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert_eq!(callee.ends_heard(), 1);
}

/// Nobody told these calls why they are over, so the user reads that the session stopped,
/// as something this side did.
#[tokio::test(start_paused = true)]
async fn a_call_that_ends_without_its_session_tells_the_user_that_the_session_stopped() {
    fn stopped(states: &[CallState]) -> bool {
        matches!(states, [CallState::CallEnded(message, false)] if message == "The session was stopped")
    }

    // The contact was removed while the accepted call was set up.
    let (mut callee, ..) = Callee::accepted().await;
    callee.slot.abandon(Some(callee.peer));
    let states = callee.heard.call_states();
    assert!(stopped(&states), "abandoned: {states:?}");

    // The user accepted while the caller moved its offer, and the offer never came again.
    let (mut callee, ringing) = Callee::ringing();
    ringing.outcome.leave(true);
    assert!(callee.slot.answer(ringing.call, true));
    assert_eq!(callee.slot.current(), CallSlotState::AwaitingRedrive);
    sleep(REDRIVE_WINDOW + TICK).await;
    let states = callee.heard.call_states();
    assert!(stopped(&states), "held from the start: {states:?}");

    // The negotiation stopped waiting in the moment the user accepted.
    let (mut callee, ringing) = Callee::ringing();
    assert!(callee.slot.answer(ringing.call, true));
    ringing.outcome.leave(false);
    let states = callee.heard.call_states();
    assert!(stopped(&states), "acceptance left unread: {states:?}");
}
