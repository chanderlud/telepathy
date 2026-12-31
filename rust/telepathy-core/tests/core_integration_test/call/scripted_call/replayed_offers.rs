use super::{ACCEPTANCE_WINDOW, HUNG_UP, OFFER, PROMPTLY, ScriptedCall};
use crate::harness::{
    MOCK_DEVICE_ID, STALE_INPUT_DEVICE_ID, ScriptedControl, read_scripted_control,
    read_scripted_control_within,
};
use std::sync::Arc;
use std::time::Duration;
use telepathy_core::engine::call::slot::CallSlotState;
use tokio::time::Instant;

/// Offers the callee remembers per peer (`INCOMING_OFFERS_PER_PEER` in
/// `directory/offers/incoming.rs`).
const OFFERS_REMEMBERED_PER_PEER: u64 = 16;

#[tokio::test(flavor = "multi_thread")]
async fn a_replayed_offer_asks_again_after_the_caller_hung_up() {
    let mut call = ScriptedCall::accepted().await;
    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;

    call.replay_asks_again().await;

    call.shut_down().await;
}

/// A new session could carry an acceptance over, so ending the call must have
/// revoked it.
#[tokio::test(flavor = "multi_thread")]
async fn a_replayed_offer_asks_again_on_a_new_session_after_the_call_ended() {
    let mut call = ScriptedCall::accepted().await;
    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.replace_session().await;

    call.replay_asks_again().await;

    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn accepting_a_replayed_offer_does_not_answer_the_next_replay() {
    let mut call = ScriptedCall::accepted().await;
    for _ in 0..2 {
        call.callee.telepathy.end_call().await;
        assert_eq!(
            read_scripted_control(&mut call.recv).await,
            ScriptedControl::Goodbye { reason: HUNG_UP }
        );
        call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
        call.replay_asks_again().await;
        call.accept_prompt().await;
    }
    call.shut_down().await;
}

/// API-02: the user presses Accept just as the caller hangs up, then the caller calls
/// again. The late press must not count for either offer.
#[tokio::test(flavor = "multi_thread")]
async fn api_02_an_accept_after_the_caller_hung_up_is_refused() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    let telepathy = Arc::clone(&call.callee.telepathy);
    let prompt_id = telepathy.call_slot().snapshot().generation;
    call.send(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;
    call.prompts.wait_cancelled().await;

    assert!(!telepathy.answer_call(prompt_id, true));
    assert_eq!(call.slot(), CallSlotState::Idle);

    call.send(ScriptedControl::hello(OFFER + 1)).await;
    call.prompts.wait_opened_count(2).await;
    assert!(!telepathy.answer_call(prompt_id, true));
    assert_eq!(
        call.slot(),
        CallSlotState::PendingIncoming,
        "the second offer still waits for its own answer"
    );

    call.accept_offer(OFFER + 1).await;
    assert!(
        !telepathy.answer_call(prompt_id, false),
        "a late refusal must not end the call either"
    );
    assert_eq!(call.slot(), CallSlotState::ActiveDirect);
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_withdrawn_offer_is_never_answered_even_after_the_callee_forgot_it() {
    for later_withdrawals in [0, OFFERS_REMEMBERED_PER_PEER] {
        let mut call = ScriptedCall::accepted().await;
        call.send(ScriptedControl::Withdraw { offer_id: OFFER })
            .await;
        call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
        // Each withdrawal takes one of the records the callee keeps for the caller.
        for later in 1..=later_withdrawals {
            call.send(ScriptedControl::Withdraw {
                offer_id: OFFER + later,
            })
            .await;
        }
        assert!(call.accepted_at.elapsed() < ACCEPTANCE_WINDOW);

        call.send(ScriptedControl::hello(OFFER)).await;
        let answer = read_scripted_control_within(&mut call.recv, Duration::from_secs(1)).await;

        assert_eq!(answer, None, "after {later_withdrawals} later withdrawals");
        assert_ne!(call.slot(), CallSlotState::ActiveDirect);
        if later_withdrawals == 0 {
            assert_eq!(
                call.prompts_opened(),
                1,
                "a remembered withdrawal needs no prompt"
            );
        }
        call.shut_down().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replayed_offer_asks_again_after_the_call_setup_failed() {
    let mut call = ScriptedCall::connected().await;
    call.use_input_device(STALE_INPUT_DEVICE_ID).await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.prompts.accept();
    call.accepted_at = Instant::now();
    call.hears_one_end().await;
    assert_eq!(call.slot(), CallSlotState::Idle);
    call.use_input_device(MOCK_DEVICE_ID).await;
    // A new session could carry an acceptance over.
    call.replace_session().await;

    call.replay_asks_again().await;

    call.shut_down().await;
}
