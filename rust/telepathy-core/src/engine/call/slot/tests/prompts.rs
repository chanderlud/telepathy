use super::callee::{Callee, Ringing};
use super::{OFFER, TICK, peer, settle_tasks};
use crate::engine::call::slot::{CallId, CallSlotState, IncomingClaim, PromptOutcome, StartedCall};
use crate::engine::directory::{OfferOver, REDRIVE_WINDOW};
use tokio::time::sleep;
use uuid::Uuid;

/// SESS-01: whatever happens to a prompt while no session waits for its answer, the call is
/// over or held, and a user who accepted hears one end.
#[tokio::test(start_paused = true)]
async fn a_prompt_without_a_session_still_settles_its_call() {
    type Event = fn(&Callee, CallId);
    let accept: Event = |callee, call| assert!(callee.slot.answer(call, true));
    let decline: Event = |callee, call| assert!(callee.slot.answer(call, false));
    let hang_up: Event = |callee, _| callee.hang_up();
    let withdraw: Event = |callee, _| callee.slot.withdraw(callee.peer, OFFER, &callee.offers);
    let start: Event = |callee, _| {
        let started = callee.slot.start(callee.peer);
        assert!(matches!(started, StartedCall::Answered(_)));
    };
    let withdraw_another: Event =
        |callee, _| callee.slot.withdraw(callee.peer, OFFER + 1, &callee.offers);
    let nothing: Event = |_, _| {};
    for (name, event, state, declined) in [
        ("accept", accept, CallSlotState::AwaitingRedrive, false),
        ("start", start, CallSlotState::AwaitingRedrive, false),
        ("decline", decline, CallSlotState::Idle, true),
        ("hang up", hang_up, CallSlotState::Idle, true),
        ("withdraw", withdraw, CallSlotState::Idle, false),
        (
            "withdraw another offer",
            withdraw_another,
            CallSlotState::PendingIncoming,
            false,
        ),
        ("nothing", nothing, CallSlotState::PendingIncoming, false),
    ] {
        let (mut callee, ringing) = Callee::ringing();
        let Ringing { outcome, call, .. } = ringing;
        settle_tasks().await;
        drop(outcome);

        event(&callee, call);
        settle_tasks().await;

        assert_eq!(callee.slot.current(), state, "{name}");
        assert_eq!(callee.ends_heard(), 0, "{name}");
        let offer = callee.offers.receive(callee.peer, OFFER);
        assert_eq!(
            offer.over(offer.deadline) == Some(OfferOver::Declined),
            declined,
            "{name}"
        );
        if state == CallSlotState::AwaitingRedrive {
            assert!(callee.continues_on(OFFER, Uuid::new_v4()), "{name}");
        }

        sleep(REDRIVE_WINDOW + TICK).await;
        if state == CallSlotState::PendingIncoming {
            assert_eq!(callee.slot.current(), CallSlotState::Idle);
            assert!(callee.heard.is_closed(call), "the prompt expired");
        }
    }

    let (mut callee, ringing) = Callee::ringing();
    let Ringing { outcome, call, .. } = ringing;
    settle_tasks().await;
    drop(outcome);
    assert!(callee.slot.answer(call, true));
    sleep(REDRIVE_WINDOW + 2 * TICK).await;
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert_eq!(callee.ends_heard(), 1, "no offer followed the acceptance");
}

/// The offer moves to another session. The prompt, its deadline and its call stay, and only
/// the newest negotiation hears the outcome.
#[tokio::test(start_paused = true)]
async fn an_open_prompt_moves_with_its_offer() {
    let (mut callee, first) = Callee::ringing();
    sleep(REDRIVE_WINDOW / 2).await;
    let claim = callee.offer(OFFER, Uuid::new_v4());
    let IncomingClaim::Prompting {
        call,
        outcome,
        transferred: true,
    } = claim
    else {
        panic!("the open prompt continues on the new session");
    };
    assert_eq!(call, first.call);
    assert!(first.outcome.await.is_err());

    sleep(REDRIVE_WINDOW / 2 + TICK).await;

    assert!(matches!(outcome.await, Ok(PromptOutcome::Unanswered)));
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert!(callee.heard.is_closed(first.call));
    assert_eq!(callee.heard.prompts_shown(), 1, "the user was asked once");

    // Another offer is another call, which prompts again.
    let mut callee = Callee::new();
    let first = callee.ring(OFFER);
    settle_tasks().await;
    let second = callee.ring(OFFER + 1);
    assert_ne!(first.call, second.call);
    settle_tasks().await;
    assert!(first.outcome.await.is_err());
    assert!(callee.heard.is_closed(first.call));
    assert!(!callee.heard.is_closed(second.call));
}

/// Something else ends the call before the user's answer arrives. The answer is refused, so the
/// frontend shows no call and there is no end to report, and it leaves a newer call alone.
#[tokio::test(start_paused = true)]
async fn an_answer_that_comes_too_late_is_refused() {
    type Close = fn(&Callee);
    let withdrawn: Close = |callee| callee.slot.withdraw(callee.peer, OFFER, &callee.offers);
    let removed: Close = |callee| callee.slot.abandon(None);
    let replaced: Close = |callee| {
        callee.ring(OFFER + 1);
    };
    let hung_up: Close = |callee| callee.hang_up();
    let answered: Close = |callee| {
        assert!(callee.slot.answer(callee.slot.snapshot().id(), false));
    };
    for (close, told_to_close) in [
        (withdrawn, true),
        (removed, true),
        (replaced, true),
        (hung_up, true),
        (answered, false),
    ] {
        let (mut callee, ringing) = Callee::ringing();
        close(&callee);
        let after = callee.slot.snapshot();

        for accept in [true, false] {
            assert!(!callee.slot.answer(ringing.call, accept));
        }

        assert_eq!(callee.slot.snapshot(), after);
        assert_eq!(callee.ends_heard(), 0);
        assert_eq!(callee.heard.is_closed(ringing.call), told_to_close);
    }
}

/// The frontend cannot show the prompt. The caller is told at once and not after the deadline.
#[tokio::test(start_paused = true)]
async fn a_prompt_that_cannot_be_shown_ends_its_call_at_once() {
    let (mut callee, ringing) = Callee::ringing();

    callee.heard.fail_prompt(ringing.call);
    settle_tasks().await;

    assert!(matches!(ringing.outcome.await, Ok(PromptOutcome::NotShown)));
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert_eq!(callee.ends_heard(), 0);
    assert!(
        matches!(
            callee.offer(OFFER + 1, Uuid::new_v4()),
            IncomingClaim::Prompting { .. }
        ),
        "the user turned nobody down"
    );
}

#[tokio::test(start_paused = true)]
async fn a_failed_negotiation_ends_only_the_call_that_still_rings_for_it() {
    let (callee, ringing) = Callee::ringing();
    callee
        .slot
        .end_ringing(callee.peer, Some(CallId(ringing.call.0 + 1)));
    callee.slot.end_ringing(peer(), Some(ringing.call));
    assert_eq!(callee.slot.current(), CallSlotState::PendingIncoming);
    callee.slot.end_ringing(callee.peer, Some(ringing.call));
    assert_eq!(callee.slot.current(), CallSlotState::Idle);

    let (callee, ..) = Callee::accepted().await;
    callee.slot.end_ringing(callee.peer, None);
    assert_eq!(
        callee.slot.current(),
        CallSlotState::PendingIncoming,
        "the user accepted it"
    );
}

/// The peer moves on to another offer while its prompts are paused. The prompt that rang
/// closes, and the new offer gets neither a prompt nor the slot.
#[tokio::test(start_paused = true)]
async fn an_offer_of_a_paused_peer_still_closes_the_prompt_it_replaces() {
    let mut callee = Callee::new();
    callee.ring(OFFER);
    callee.ring(OFFER + 1);
    let third = callee.ring(OFFER + 2);
    settle_tasks().await;

    let claim = callee.offer(OFFER + 3, Uuid::new_v4());

    assert!(matches!(claim, IncomingClaim::Paused));
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert!(third.outcome.await.is_err());
    assert!(callee.heard.is_closed(third.call));
    assert_eq!(callee.heard.prompts_shown(), 3);
    assert_eq!(callee.ends_heard(), 0);
}
