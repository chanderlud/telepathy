use super::{
    ACCEPTANCE_WINDOW, HUNG_UP, OFFER, PROMPTLY, SESSION_REPLACED, SESSION_STOPPED, ScriptedCall,
    audio_host,
};
use crate::harness::{
    OutputOpenGate, ScriptedControl, ScriptedRecv, ScriptedSend, call_state_snapshot,
    log_lines_containing, open_scripted_session, read_scripted_control,
    read_scripted_control_within, send_scripted_control, wait_for_connected, wait_for_log_line,
};
use iroh::endpoint::Connection;
use std::time::Duration;
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::CallState;
use tokio::time::{Instant, sleep};

#[tokio::test(flavor = "multi_thread")]
async fn a_call_moves_to_the_replacement_session_without_ending() {
    let mut call = ScriptedCall::accepted().await;
    call.lose_session(SESSION_REPLACED).await;
    call.replace_session().await;

    call.send(ScriptedControl::hello(OFFER)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER),
        "the re-driven offer is the call the user already accepted"
    );
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    assert_eq!(call.prompts_opened(), 1);
    assert_eq!(
        call.ends_heard(),
        0,
        "the frontend must keep showing the call"
    );
    // A hang-up that the resumed call reads while its devices open ends it unreported.
    wait_for_connected(&call.states, "the resumed call").await;
    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    call.hears_one_end().await;
    assert_eq!(
        call.count(|state| matches!(state, CallState::Connected)),
        1,
        "the call the frontend shows did not connect again"
    );
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replay_on_the_session_reported_lost_cannot_take_the_call_over() {
    let mut call = ScriptedCall::accepted().await;
    call.lose_session(SESSION_REPLACED).await;

    call.send(ScriptedControl::hello(OFFER)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Busy { offer_id: OFFER }
    );
    assert_eq!(
        call.prompts_opened(),
        1,
        "the frontend still shows the held call"
    );
    assert_eq!(call.slot(), CallSlotState::AwaitingRedrive);
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn hanging_up_a_held_call_revokes_the_acceptance_silently() {
    let mut call = ScriptedCall::accepted().await;
    call.lose_session(SESSION_STOPPED).await;

    call.callee.telepathy.end_call().await;

    assert_eq!(
        call.slot(),
        CallSlotState::Idle,
        "the slot is free when end_call returns"
    );
    call.replace_session().await;
    call.replay_asks_again().await;
    assert_eq!(
        call.ends_heard(),
        0,
        "the user ended the call and needs no notice"
    );
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_call_ends_once_when_the_caller_withdraws_it() {
    let mut call = ScriptedCall::accepted().await;
    call.lose_session(SESSION_STOPPED).await;

    call.send(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;

    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.hears_one_end().await;
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_call_ends_once_when_its_contact_is_removed() {
    let mut call = ScriptedCall::accepted().await;
    call.lose_session(SESSION_STOPPED).await;

    call.callee.telepathy.stop_session(&call.caller).await;

    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.hears_one_end().await;
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_call_ends_once_at_shutdown() {
    let mut call = ScriptedCall::accepted().await;
    call.lose_session(SESSION_STOPPED).await;

    call.callee.telepathy.shutdown().await;

    assert_eq!(call.slot(), CallSlotState::Idle);
    call.hears_one_end().await;
    call.endpoint.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_call_ends_once_when_nobody_redrives_it() {
    let mut call = ScriptedCall::accepted().await;
    call.lose_session(SESSION_STOPPED).await;

    wait_for_log_line(
        &["held_call_ended", &call.caller.get_peer_id().to_string()],
        "the held call ends when its acceptance expires",
    )
    .await;

    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.hears_one_end().await;
    assert!(
        log_lines_containing(&["accepted_answer_transferred"]).is_empty(),
        "nothing took the call over"
    );
    call.shut_down().await;
}

/// The controller has stopped listening and the call is not held yet.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_between_losing_the_session_and_the_hold_ends_the_call() {
    let closing = OutputOpenGate::default();
    let mut call =
        ScriptedCall::accepted_with(audio_host().with_input_close_gate(closing.clone())).await;
    wait_for_connected(&call.states, "the call whose microphone will close").await;
    call.send(ScriptedControl::Goodbye {
        reason: SESSION_REPLACED,
    })
    .await;
    let entered = closing.clone();
    tokio::task::spawn_blocking(move || entered.wait_until_entered())
        .await
        .unwrap();

    call.hang_up_while(|| closing.release()).await;

    call.replace_session().await;
    call.replay_asks_again().await;
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

/// Too long after the acceptance for the caller to send the offer again.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_lost_long_after_the_acceptance_ends_the_call_at_once() {
    for replaced in [true, false] {
        let mut call = ScriptedCall::accepted().await;
        tokio::time::sleep_until(call.accepted_at + ACCEPTANCE_WINDOW).await;
        if replaced {
            call.replace_session().await;
        } else {
            call.send(ScriptedControl::Goodbye {
                reason: SESSION_STOPPED,
            })
            .await;
        }

        call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
        call.hears_one_end().await;
        call.shut_down().await;
    }
}

/// Nothing sends the offer of a call again once its caller has connected.
#[tokio::test(flavor = "multi_thread")]
async fn a_caller_whose_active_session_is_replaced_hears_one_end() {
    let mut call = ScriptedCall::connected().await;
    let offer_id = call.place_call().await;
    call.send(ScriptedControl::hello_ack(offer_id)).await;
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;

    call.replace_session().await;

    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.hears_one_end().await;
    call.shut_down().await;
}

/// The callee keeps its session, so the caller's new one waits behind it and reads the
/// offer while the old call still holds the slot.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_moves_to_a_session_that_waited_behind_the_old_one() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.accept_prompt().await;
    let (_connection, mut send, mut recv) =
        open_scripted_session(&call.endpoint, call.callee_id).await;

    send_scripted_control(&mut send, ScriptedControl::hello(OFFER)).await;
    assert_eq!(
        read_scripted_control_within(&mut recv, Duration::from_millis(500)).await,
        None,
        "the user accepted this offer, so it waits for the old session to end"
    );
    call.connection.close(0u32.into(), b"path lost");

    assert_eq!(
        read_scripted_control(&mut recv).await,
        ScriptedControl::hello_ack(OFFER)
    );
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    assert_eq!(call.prompts_opened(), 1);
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

/// Starts an accepted call and waits for a second connection to buffer its offer.
async fn open_waiting_offer(call: &mut ScriptedCall) -> (Connection, ScriptedSend, ScriptedRecv) {
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.accept_prompt().await;
    let (connection, mut send, recv) = open_scripted_session(&call.endpoint, call.callee_id).await;
    send_scripted_control(&mut send, ScriptedControl::hello(OFFER)).await;
    wait_for_log_line(
        &[
            "session_candidate_message_buffered",
            &call.caller.get_peer_id().to_string(),
        ],
        "the waiting session reads the offer",
    )
    .await;
    (connection, send, recv)
}

/// Promotes the waiting connection after both the offer and Goodbye were buffered.
async fn promote_with_buffered_goodbye(
    call: &mut ScriptedCall,
    reason: u32,
) -> (Connection, ScriptedSend, ScriptedRecv) {
    let (connection, mut send, recv) = open_waiting_offer(call).await;
    send_scripted_control(&mut send, ScriptedControl::Goodbye { reason }).await;
    wait_for_log_line(
        &[
            "session_candidate_followup_buffered",
            &call.caller.get_peer_id().to_string(),
        ],
        "the waiting session reads the Goodbye before promotion",
    )
    .await;
    call.connection.close(0u32.into(), b"path lost");
    (connection, send, recv)
}

#[tokio::test(flavor = "multi_thread")]
async fn sess_04_a_hang_up_buffered_behind_a_redriven_offer_ends_the_call() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let (_connection, _send, mut recv) = promote_with_buffered_goodbye(&mut call, HUNG_UP).await;
    assert_eq!(
        read_scripted_control(&mut recv).await,
        ScriptedControl::hello_ack(OFFER),
        "precondition: the promoted session answers the offer the user accepted"
    );
    let promoted_at = Instant::now();

    while call.slot() != CallSlotState::Idle && promoted_at.elapsed() < Duration::from_secs(15) {
        sleep(Duration::from_millis(50)).await;
    }

    let slot = call.slot();
    let states = call_state_snapshot(&call.states);
    assert_eq!(
        slot,
        CallSlotState::Idle,
        "the caller hung up, so the call must end; states {states:?}"
    );
    call.shut_down().await;
}

/// SESS-04: the same with the goodbye of a caller whose own dial replaced the session. The
/// call must be held for the next session.
#[tokio::test(flavor = "multi_thread")]
async fn sess_04_a_replacement_goodbye_buffered_behind_an_offer_holds_the_call() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let (_connection, _send, mut recv) =
        promote_with_buffered_goodbye(&mut call, SESSION_REPLACED).await;
    assert_eq!(
        read_scripted_control(&mut recv).await,
        ScriptedControl::hello_ack(OFFER)
    );
    let promoted_session = call
        .callee
        .telepathy
        .session_id(&call.caller.get_peer_id())
        .await
        .expect("the promoted session answered the offer");
    wait_for_log_line(
        &["accepted_call_held", &promoted_session.to_string()],
        "the promoted session held the call because of the replacement Goodbye",
    )
    .await;
    assert_eq!(call.slot(), CallSlotState::AwaitingRedrive);
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sess_04_control_a_hang_up_after_promotion_ends_the_call() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let (_connection, mut send, mut recv) = open_waiting_offer(&mut call).await;
    call.connection.close(0u32.into(), b"path lost");
    assert_eq!(
        read_scripted_control(&mut recv).await,
        ScriptedControl::hello_ack(OFFER)
    );
    send_scripted_control(&mut send, ScriptedControl::Goodbye { reason: HUNG_UP }).await;
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.shut_down().await;
}

/// SESS-04, control: a real caller that hangs up on an unanswered offer sends a Withdraw,
/// which the waiting session does read behind the offer.
#[tokio::test(flavor = "multi_thread")]
async fn sess_04_control_a_buffered_withdrawal_is_not_skipped() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let (_connection, mut send, mut recv) = open_waiting_offer(&mut call).await;
    send_scripted_control(&mut send, ScriptedControl::Withdraw { offer_id: OFFER }).await;
    wait_for_log_line(
        &[
            "session_candidate_offer_withdrawn",
            &call.caller.get_peer_id().to_string(),
            &OFFER.to_string(),
        ],
        "the waiting session processes the Withdraw before promotion",
    )
    .await;
    call.connection.close(0u32.into(), b"path lost");
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.hears_one_end().await;
    assert_eq!(
        read_scripted_control_within(&mut recv, Duration::from_secs(1)).await,
        None
    );
    call.shut_down().await;
}

/// Both sides called at once and the callee gave way, so calling the peer was the user's
/// consent to its offer.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_both_sides_placed_moves_to_the_replacement_session() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    call.place_call().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER)
    );
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;

    call.connection.close(0u32.into(), b"path lost");
    call.wait_for_slot(CallSlotState::AwaitingRedrive, PROMPTLY)
        .await;
    call.replace_session().await;
    call.send(ScriptedControl::hello(OFFER)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER)
    );
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    assert_eq!(call.prompts_opened(), 0);
    assert_eq!(call.ends_heard(), 0);

    call.callee.telepathy.end_call().await;
    call.accepted_at = Instant::now();
    let used_session = call
        .callee
        .telepathy
        .session_id(&call.caller.get_peer_id())
        .await
        .expect("the call ended on a live session");
    // After hanging up, finish the stream and wait for the callee to retire it.
    // The next dial sorts last and would wait behind a session still being torn down.
    call.send
        .get_mut()
        .finish()
        .expect("finish the control stream");
    wait_for_log_line(
        &["session_cleaned_up", &used_session.to_string()],
        "the session that carried the hung-up call has retired",
    )
    .await;
    call.replace_session().await;
    call.replay_asks_again().await;
    call.shut_down().await;
}
