//! The user's acceptance of an offer, and the call it holds when a session goes away.

use super::callee::{Callee, Ringing};
use super::{OFFER, TICK, notice, peer};
use crate::engine::call::slot::{CallId, CallSlotState, EndNotice, IncomingClaim, StartedCall};
use crate::engine::directory::REDRIVE_WINDOW;
use crate::types::CallState;
use std::sync::{Arc, Barrier};
use std::time::Duration;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
use tokio::time::{advance, sleep};
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

#[tokio::test(start_paused = true)]
async fn an_acceptance_carries_over_to_each_replacement_once() {
    let (callee, accepted_on, _) = Callee::accepted().await;
    let (replacement, next) = (Uuid::new_v4(), Uuid::new_v4());

    assert!(
        !callee.continues_on(OFFER, accepted_on),
        "the session the user accepted on has already used the acceptance"
    );
    assert!(callee.continues_on(OFFER, replacement));
    assert!(
        !callee.continues_on(OFFER, replacement),
        "a replay on the replacement must not be answered for the user"
    );
    assert!(callee.continues_on(OFFER, next));
    assert!(!callee.continues_on(OFFER + 1, Uuid::new_v4()));
}

/// Only the peer the user accepted can go on with the call, whatever offer another one names.
#[tokio::test(start_paused = true)]
async fn another_peer_gets_nothing_of_an_accepted_call() {
    let (accepted, ..) = Callee::accepted().await;
    let (held, _) = Callee::held().await;
    for mut callee in [accepted, held] {
        let before = callee.slot.snapshot();
        let accepted = std::mem::replace(&mut callee.peer, peer());

        assert!(matches!(callee.slot.start(callee.peer), StartedCall::Busy));
        let claim = callee.offer(OFFER, Uuid::new_v4());
        assert!(matches!(claim, IncomingClaim::Busy { .. }));
        callee.slot.withdraw(callee.peer, OFFER, &callee.offers);
        callee.slot.end_own_call(callee.peer, notice());
        callee.slot.end_ringing(callee.peer, None);
        callee.slot.abandon(Some(callee.peer));
        assert_eq!(callee.slot.snapshot(), before);

        callee.peer = accepted;
        assert!(callee.continues_on(OFFER, Uuid::new_v4()));
        assert_eq!(callee.ends_heard(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn an_acceptance_ends_with_its_call_a_hang_up_or_a_withdrawal() {
    type End = fn(&Callee, CallId);
    let ended: End = |callee, owner| assert!(callee.slot.end(owner, None));
    let ended_and_rings_again: End = |callee, owner| {
        assert!(callee.slot.end(owner, None));
        callee.ring(OFFER + 1);
    };
    let hung_up: End = |callee, _| callee.hang_up();
    let withdrawn: End = |callee, _| callee.slot.withdraw(callee.peer, OFFER, &callee.offers);
    let removed: End = |callee, _| callee.slot.abandon(Some(callee.peer));
    for end in [ended, ended_and_rings_again, hung_up, withdrawn, removed] {
        let (callee, _, owner) = Callee::accepted().await;
        let another = Uuid::new_v4();
        assert!(
            callee
                .slot
                .can_carry_acceptance(callee.peer, OFFER, another)
        );

        end(&callee, owner);

        assert!(!callee.continues_on(OFFER, another));
    }
}

#[tokio::test(start_paused = true)]
async fn an_acceptance_expires_from_the_first_answer_however_often_it_is_carried() {
    let (callee, ..) = Callee::accepted().await;

    advance(REDRIVE_WINDOW / 2).await;
    assert!(callee.continues_on(OFFER, Uuid::new_v4()));
    advance(REDRIVE_WINDOW / 2).await;

    assert!(!callee.continues_on(OFFER, Uuid::new_v4()));
}

/// The negotiation leaves its prompt in the moment the user accepts. Whoever comes second, the
/// call is with the negotiation or held, and never left behind.
#[tokio::test(flavor = "multi_thread")]
async fn an_acceptance_is_never_lost_between_a_prompt_and_its_negotiation() {
    for _ in 0..2_000 {
        let (callee, ringing) = Callee::ringing();
        let Ringing { outcome, call, .. } = ringing;
        let start = Arc::new(Barrier::new(2));
        let user = {
            let (slot, start) = (callee.slot.clone(), Arc::clone(&start));
            tokio::task::spawn_blocking(move || {
                start.wait();
                assert!(slot.answer(call, true));
            })
        };
        start.wait();
        std::thread::yield_now();
        drop(outcome);
        user.await.unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        while callee.slot.current() != CallSlotState::AwaitingRedrive {
            assert!(
                Instant::now() < deadline,
                "the accepted call must be held; it is {:?}",
                callee.slot.current()
            );
            tokio::task::yield_now().await;
        }
    }
}

/// The negotiation stopped waiting in the moment the user accepted, and its session is
/// still there. No other session sends the offer again, so the call is not held.
#[tokio::test(start_paused = true)]
async fn an_acceptance_left_unread_on_a_live_session_ends_its_call() {
    let (mut callee, ringing) = Callee::ringing();
    assert!(callee.slot.answer(ringing.call, true));

    ringing.outcome.leave(false);

    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert_eq!(callee.ends_heard(), 1);
}

/// Everything that can resolve a held call, on either side of the moment the acceptance
/// expires.
#[tokio::test(start_paused = true)]
async fn a_held_call_resolves_once_around_its_expiry() {
    type Step = fn(&Callee, CallId);
    let redriven: Step = |callee, _| {
        callee.continues_on(OFFER, Uuid::new_v4());
    };
    let withdrawn: Step = |callee, _| callee.slot.withdraw(callee.peer, OFFER, &callee.offers);
    let hung_up: Step = |callee, _| callee.hang_up();
    let removed: Step = |callee, _| callee.slot.abandon(Some(callee.peer));
    for (step, state, ends) in [
        (redriven, CallSlotState::PendingIncoming, 0),
        (withdrawn, CallSlotState::Idle, 1),
        (hung_up, CallSlotState::Idle, 0),
        (removed, CallSlotState::Idle, 1),
    ] {
        let (mut callee, owner) = Callee::held().await;
        sleep(REDRIVE_WINDOW - 5 * TICK).await;
        step(&callee, owner);
        sleep(10 * TICK).await;
        assert_eq!(callee.slot.current(), state);
        assert_eq!(callee.ends_heard(), ends);

        let (mut callee, owner) = Callee::held().await;
        sleep(REDRIVE_WINDOW + TICK).await;
        assert_eq!(callee.slot.current(), CallSlotState::Idle);
        step(&callee, owner);
        assert_eq!(callee.ends_heard(), 1, "the expiry reported the end");
    }

    let (mut callee, session, owner) = Callee::accepted().await;
    sleep(REDRIVE_WINDOW).await;
    callee.slot.settle(owner, session, true, notice());
    assert_eq!(
        callee.slot.current(),
        CallSlotState::Idle,
        "too late to hold"
    );
    assert_eq!(callee.ends_heard(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_held_call_that_expires_ends_with_the_notice_it_was_held_with() {
    let (mut callee, session, owner) = Callee::accepted().await;
    let held_with: EndNotice = ("Mateo García hat aufgelegt".into(), true);
    callee.slot.settle(owner, session, true, held_with.clone());
    assert_eq!(callee.slot.current(), CallSlotState::AwaitingRedrive);

    sleep(REDRIVE_WINDOW + TICK).await;

    let states = callee.heard.call_states();
    assert!(
        matches!(states.as_slice(), [CallState::CallEnded(message, true)] if *message == held_with.0),
        "{states:?}"
    );
}

/// The hang-up on the first call was preempted until a second one was held.
#[tokio::test(start_paused = true)]
async fn a_late_hang_up_leaves_a_newer_held_call_alone() {
    let (callee, first) = Callee::held().await;
    callee.slot.abandon(Some(callee.peer));
    let ringing = callee.ring(OFFER + 1);
    assert!(callee.slot.answer(ringing.call, true));
    assert!(ringing.outcome.await.is_ok());
    let second = callee.slot.snapshot().id();
    callee.slot.settle(second, ringing.session, true, notice());

    callee.slot.hang_up(first, |_, _| {});

    assert_eq!(callee.slot.current(), CallSlotState::AwaitingRedrive);
    callee.slot.hang_up(second, |_, _| {});
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
}

/// Run against the hold and the re-drive in every order the scheduler produces, a hang-up
/// always ends the call.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_wins_against_a_hold_and_a_redrive_in_any_order() {
    for _ in 0..1_000 {
        let (callee, session, call) = Callee::accepted().await;
        let slot = callee.slot.clone();
        let start = Arc::new(Barrier::new(2));
        let negotiation = {
            let start = Arc::clone(&start);
            tokio::task::spawn_blocking(move || {
                start.wait();
                callee.slot.settle(call, session, true, notice());
                callee.continues_on(OFFER, Uuid::new_v4());
                callee
            })
        };
        start.wait();
        slot.hang_up(call, |_, _| {});

        let mut callee = negotiation.await.unwrap();
        assert!(!slot.is_current(call));
        assert_eq!(callee.ends_heard(), 0);
    }
}

/// The caller sends the accepted offer again, and the session that claims it goes away before
/// it reads the answer. The call is held as before and ends when the acceptance does.
#[tokio::test(start_paused = true)]
async fn a_carried_call_that_nobody_reads_is_held_until_the_acceptance_ends() {
    let (mut callee, call) = Callee::held().await;
    let claim = callee.offer(OFFER, Uuid::new_v4());
    assert!(matches!(&claim, IncomingClaim::Accepted(_)));
    assert_eq!(callee.slot.current(), CallSlotState::PendingIncoming);

    drop(claim);

    assert_eq!(callee.slot.current(), CallSlotState::AwaitingRedrive);
    assert!(callee.slot.is_current(call));
    assert_eq!(callee.ends_heard(), 0);
    sleep(REDRIVE_WINDOW + TICK).await;
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert_eq!(callee.ends_heard(), 1);
}
