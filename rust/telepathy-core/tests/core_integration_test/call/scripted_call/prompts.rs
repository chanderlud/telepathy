use super::{
    ACCEPTANCE_WINDOW, HUNG_UP, OFFER, PROMPTLY, SESSION_REPLACED, SESSION_STOPPED, ScriptedCall,
};
use crate::harness::{
    ScriptedControl, ScriptedRejectReason, log_lines_containing, read_scripted_control,
    read_scripted_control_within, wait_for_log_line, write_without_pause,
};
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use telepathy_core::engine::call::slot::CallSlotState;
use tokio::time::{Instant, sleep};

/// The caller moved on to another offer without withdrawing the first one, as a caller
/// does whose negotiation failed.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_03_an_offer_that_follows_an_open_prompt_asks_the_user() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    let next_offer = OFFER + 1;
    call.send(ScriptedControl::hello(next_offer)).await;

    call.prompts.wait_cancelled().await;
    call.prompts.wait_opened_count(2).await;
    call.accept_offer(next_offer).await;
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

/// The caller's answers to an offer the user gave up arrive while the caller's own offer
/// rings. They say nothing about that offer.
#[tokio::test(flavor = "multi_thread")]
async fn late_answers_to_the_users_own_offer_leave_the_callers_prompt_open() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    let offer_id = OFFER + 1;
    let reason = ScriptedRejectReason::Declined;
    let late_answers = [
        ScriptedControl::Busy { offer_id },
        ScriptedControl::Reject { offer_id, reason },
        ScriptedControl::hello_ack(offer_id),
    ];
    for answer in late_answers.clone() {
        call.send(answer).await;
    }
    let closed = || call.prompts.cancelled.load(Relaxed) > 0;
    let read = || log_lines_containing(&["stale_offer_answer_ignored"]).len() >= late_answers.len();
    let deadline = Instant::now() + PROMPTLY;
    while !read() && !closed() && Instant::now() < deadline {
        sleep(Duration::from_millis(10)).await;
    }

    assert!(
        read() && !closed(),
        "the prompt closed or the answers were not read"
    );
    call.accept_offer(OFFER).await;
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

/// The callee reads something it cannot decode while the caller's offer rings, and stops
/// ringing. The caller still waits for its answer.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_14_a_prompt_that_closes_on_an_unreadable_message_answers_its_offer() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    let no_message_has_this_tag = tokio_util::bytes::Bytes::from_static(&[0xff; 4]);
    futures_util::SinkExt::send(&mut call.send, no_message_has_this_tag)
        .await
        .unwrap();
    call.prompts.wait_cancelled().await;

    let answer = read_scripted_control_within(&mut call.recv, Duration::from_secs(2)).await;
    let declined = ScriptedControl::Reject {
        offer_id: OFFER,
        reason: ScriptedRejectReason::Declined,
    };
    assert_eq!(answer, Some(declined));
    assert_eq!(call.slot(), CallSlotState::Idle);
    call.shut_down().await;
}

/// A caller that says goodbye while its offer rings waits for no answer. After a plain
/// goodbye the prompt closes, and after a lost session it waits for the offer to come
/// again.
#[tokio::test(flavor = "multi_thread")]
async fn a_goodbye_during_the_prompt_gets_no_answer() {
    for (reason, left) in [
        (HUNG_UP, CallSlotState::Idle),
        (SESSION_STOPPED, CallSlotState::PendingIncoming),
        (SESSION_REPLACED, CallSlotState::PendingIncoming),
    ] {
        let mut call = ScriptedCall::connected().await;
        call.send(ScriptedControl::hello(OFFER)).await;
        call.prompts.wait_opened().await;

        call.send(ScriptedControl::Goodbye { reason }).await;

        call.assert_silent().await;
        assert_eq!(call.slot(), left, "after a goodbye with reason {reason}");
        call.shut_down().await;
    }
}

/// The caller writes withdrawals of other offers without a pause, so the callee nearly
/// always has one to read while its user answers.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_05_an_accept_is_answered_while_the_caller_keeps_writing() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    let another_offer = ScriptedControl::Withdraw {
        offer_id: OFFER + 1,
    };
    let answer = tokio::select! {
        answer = async {
            sleep(Duration::from_millis(500)).await;
            call.prompts.accept();
            read_scripted_control_within(&mut call.recv, Duration::from_millis(1500)).await
        } => answer,
        () = write_without_pause(&mut call.send, another_offer) => {
            panic!("the callee closed the session")
        }
    };

    assert_eq!(answer, Some(ScriptedControl::hello_ack(OFFER)));
    call.shut_down().await;
}

/// The same while the app shuts down with the prompt open.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_05_a_shutdown_finishes_while_the_caller_keeps_writing() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    let another_offer = ScriptedControl::Busy {
        offer_id: OFFER + 1,
    };
    let shutdown = async {
        sleep(Duration::from_millis(500)).await;
        let started = Instant::now();
        call.callee.telepathy.shutdown().await;
        started.elapsed()
    };
    let (took, ()) = tokio::join!(shutdown, write_without_pause(&mut call.send, another_offer));

    assert!(
        took < Duration::from_millis(1500),
        "the shutdown waited {took:?} for the caller to pause"
    );
    call.endpoint.close().await;
}

/// CALL-01: the caller's own dial replaces the session under an open prompt, and the
/// caller hangs up before it sends the offer again.
#[tokio::test(flavor = "multi_thread")]
async fn call_01_an_offer_withdrawn_on_the_replacement_frees_the_slot() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    call.replace_session_with(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;

    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    assert_eq!(call.prompts_opened(), 1);
    assert_eq!(call.ends_heard(), 0, "the user never answered this call");
    call.place_call().await;
    call.shut_down().await;
}

/// CALL-01, control: the same withdrawal on the session that holds the prompt.
#[tokio::test(flavor = "multi_thread")]
async fn call_01_control_an_offer_withdrawn_on_its_own_session_frees_the_slot() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    call.send(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;

    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.shut_down().await;
}

/// CALL-01: the same replacement, after which the caller never mentions the offer again.
#[tokio::test(flavor = "multi_thread")]
async fn call_01_an_offer_nobody_redrives_frees_the_slot_at_its_deadline() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    call.replace_session().await;

    call.wait_for_slot(CallSlotState::Idle, ACCEPTANCE_WINDOW + PROMPTLY)
        .await;
    assert_eq!(call.prompts_opened(), 1);
    assert_eq!(call.ends_heard(), 0, "the user never answered this call");
    call.shut_down().await;
}

/// The caller's own dial replaces the session under an open prompt, and the caller sends the
/// same offer again on the new one. The user is asked once and answers there.
#[tokio::test(flavor = "multi_thread")]
async fn an_open_prompt_moves_to_the_callers_replacement_session() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    call.replace_session().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    wait_for_log_line(
        &[
            "accept_prompt_transferred",
            &call.caller.get_peer_id().to_string(),
        ],
        "the new session takes the open prompt over",
    )
    .await;
    call.accept_prompt().await;

    assert_eq!(call.prompts_opened(), 1);
    assert_eq!(call.prompts.cancelled.load(Relaxed), 0);
    call.shut_down().await;
}

/// The frontend plays a caller's ringtone only when the prompt carries one, and the prompt
/// carries one only while the user allows custom ringtones.
#[tokio::test(flavor = "multi_thread")]
async fn a_callers_ringtone_reaches_the_prompt_only_while_the_user_allows_it() {
    let ringtone = vec![0x5e; 64];
    for (allowed, shown) in [(true, Some(ringtone.clone())), (false, None)] {
        let mut call = ScriptedCall::connected().await;
        call.callee.telepathy.set_play_custom_ringtones(allowed);
        let mut offer = ScriptedControl::hello(OFFER);
        if let ScriptedControl::Hello { ringtone: sent, .. } = &mut offer {
            *sent = Some(ringtone.clone());
        }

        call.send(offer).await;
        call.prompts.wait_opened().await;

        let came_with = call.prompts.latest_ringtone.lock().unwrap().clone();
        assert_eq!(came_with, shown, "custom ringtones allowed: {allowed}");
        call.shut_down().await;
    }
}

/// An idle session checks the ringtone of an offer like a crossing offer's, and ends on
/// one that no app sends.
#[tokio::test(flavor = "multi_thread")]
async fn an_offer_with_an_oversized_ringtone_is_declined_and_ends_the_session() {
    const RINGTONE_LIMIT: usize = 4 * 1024 * 1024;
    let mut call = ScriptedCall::connected().await;
    let mut offer = ScriptedControl::hello(OFFER);
    if let ScriptedControl::Hello { ringtone, .. } = &mut offer {
        *ringtone = Some(vec![1; RINGTONE_LIMIT + 1]);
    }

    call.send(offer).await;

    let declined = ScriptedControl::Reject {
        offer_id: OFFER,
        reason: ScriptedRejectReason::Declined,
    };
    assert_eq!(read_scripted_control(&mut call.recv).await, declined);
    tokio::time::timeout(PROMPTLY, call.connection.closed())
        .await
        .expect("the session ends");
    assert_eq!(call.prompts_opened(), 0);
    call.shut_down().await;
}

/// A crossing offer is checked like any other one.
#[tokio::test(flavor = "multi_thread")]
async fn a_crossing_offer_with_an_oversized_ringtone_is_declined() {
    const RINGTONE_LIMIT: usize = 4 * 1024 * 1024;
    for (length, answer) in [
        (RINGTONE_LIMIT, ScriptedControl::hello_ack(OFFER)),
        (
            RINGTONE_LIMIT + 1,
            ScriptedControl::Reject {
                offer_id: OFFER,
                reason: ScriptedRejectReason::Declined,
            },
        ),
    ] {
        let mut call = ScriptedCall::connected_sorting_last().await;
        call.place_call().await;
        let mut offer = ScriptedControl::hello(OFFER);
        if let ScriptedControl::Hello { ringtone, .. } = &mut offer {
            *ringtone = Some(vec![1; length]);
        }

        call.send(offer).await;

        assert_eq!(
            read_scripted_control(&mut call.recv).await,
            answer,
            "a ringtone of {length} bytes"
        );
        call.shut_down().await;
    }
}
