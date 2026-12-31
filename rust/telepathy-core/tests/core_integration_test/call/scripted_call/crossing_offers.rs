use super::{HUNG_UP, OFFER, PROMPTLY, ScriptedCall, audio_host, ordered_keys};
use crate::harness::{
    InputSampleRateGate, MOCK_DEVICE_ID, STALE_INPUT_DEVICE_ID, ScriptedControl,
    call_state_snapshot, log_lines_containing, open_scripted_session, open_scripted_session_with,
    read_scripted_control, send_scripted_control, wait_for_connected, wait_for_log_line,
};
use std::time::Duration;
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::CallState;
use tokio::time::{Instant, sleep};

/// The peer sorts first, so it gave way to the user's offer and dropped its own. The user
/// then accepts that dropped offer, and the peer's answer to the user's offer shows that
/// the peer is not in the call.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_a_call_ends_when_the_peer_gave_way_to_an_offer_the_user_withdrew() {
    let mut call = ScriptedCall::connected().await;
    let own_offer = call.place_call().await;
    call.callee.telepathy.end_call().await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Withdraw {
            offer_id: own_offer
        }
    );

    // The peer wrote both before it read the withdrawal.
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.accept_prompt().await;
    // The answer reaches the call that runs. `media/opening_devices.rs` has it arrive while
    // a device opens.
    wait_for_connected(&call.states, "the accepted call").await;
    call.send(ScriptedControl::hello_ack(own_offer)).await;

    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.hears_one_end().await;
    let states = call_state_snapshot(&call.states);
    assert!(
        matches!(
            states.as_slice(),
            [CallState::Connected, CallState::CallEnded(_, true)]
        ),
        "the user must hear that the call the peer is not in ended: {states:?}"
    );

    // The peer answers the acceptance of its dropped offer with a goodbye, which can
    // arrive during the user's next call.
    let next_offer = call.place_call().await;
    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    call.send(ScriptedControl::hello_ack(next_offer)).await;
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    call.shut_down().await;
}

/// The user sorts first, gave way to the peer's offer and dropped its own. The peer
/// withdrew its offer and then accepts the dropped one, so it shows a call that does not
/// exist.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_an_acceptance_of_an_offer_dropped_by_giving_way_is_answered_with_a_goodbye() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let own_offer = call.place_call().await;

    call.send(ScriptedControl::hello(OFFER)).await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER),
        "precondition: the user gives way and answers the peer's offer"
    );
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    call.send(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;

    call.send(ScriptedControl::hello_ack(own_offer)).await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Goodbye { reason: HUNG_UP }
    );
    call.hears_one_end().await;
    assert_eq!(call.slot(), CallSlotState::Idle);

    // The peer hung up on that call at the same moment, and its goodbye arrives during
    // the user's next call.
    let next_offer = call.place_call().await;
    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    call.send(ScriptedControl::hello_ack(next_offer)).await;
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    call.shut_down().await;
}

/// The same crossing, but the user calls again before the peer's acceptance of the
/// dropped offer arrives. The new call keeps ringing.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_an_acceptance_of_a_dropped_offer_gets_its_goodbye_during_the_next_call() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let dropped_offer = call.place_call().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER),
        "precondition: the user gives way and answers the peer's offer"
    );
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    call.send(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;

    let live_offer = call.place_call().await;
    call.send(ScriptedControl::hello_ack(dropped_offer)).await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Goodbye { reason: HUNG_UP }
    );
    assert_eq!(call.slot(), CallSlotState::PendingOutgoing);
    // The peer's own goodbye for the call that does not exist crosses that one.
    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    call.send(ScriptedControl::hello_ack(live_offer)).await;
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    call.shut_down().await;
}

/// Checks that the user's own call still rings and connects after the peer withdrew OFFER.
async fn assert_own_call_survives_withdrawal(call: &mut ScriptedCall, own_offer: u64) {
    call.send(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;
    call.assert_silent().await;
    let states = call_state_snapshot(&call.states);
    assert_eq!(
        call.slot(),
        CallSlotState::PendingOutgoing,
        "withdrawing the peer's offer must leave the user's own call ringing; {states:?}"
    );
    assert!(states.is_empty(), "{states:?}");
    call.send(ScriptedControl::hello_ack(own_offer)).await;
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
}

/// SESS-03: both users call at once, and the peer hangs up on its own offer before it
/// reads the user's. The app sorts last, so it keeps waiting for an answer to its offer.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_a_withdrawn_crossing_offer_leaves_the_users_own_call_ringing() {
    let mut call = ScriptedCall::connected().await;
    let own_offer = call.place_call().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    assert_own_call_survives_withdrawal(&mut call, own_offer).await;
    call.shut_down().await;
}

/// SESS-03: the user declines the peer's offer and calls back while the peer's withdrawal
/// of that offer is still on its way.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_a_late_withdrawal_leaves_the_call_back_ringing() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.callee.telepathy.end_call().await;
    let own_offer = call.place_call().await;
    assert_own_call_survives_withdrawal(&mut call, own_offer).await;
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sess_03_a_withdrawal_of_an_unknown_offer_leaves_the_users_own_call_ringing() {
    let mut call = ScriptedCall::connected().await;
    let own_offer = call.place_call().await;
    // The peer's offer ids are its own, so even the user's offer id names none of the
    // user's offers when the peer withdraws it.
    call.send(ScriptedControl::Withdraw {
        offer_id: own_offer,
    })
    .await;
    assert_own_call_survives_withdrawal(&mut call, own_offer).await;
    call.shut_down().await;
}

/// The new session finds the user's call and the peer's offer at the same time, and takes
/// either first. Whichever it is, the failed setup ends the call it was for.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_setup_for_a_crossed_offer_ends_the_users_own_call() {
    let mut call = ScriptedCall::connected().await;
    for round in 0..10 {
        call.use_input_device(MOCK_DEVICE_ID).await;
        let ends = call.ends_heard();
        call.place_call().await;
        call.use_input_device(STALE_INPUT_DEVICE_ID).await;

        call.replace_session_with(ScriptedControl::hello(OFFER + round))
            .await;

        let deadline = Instant::now() + PROMPTLY;
        while call.slot() == CallSlotState::PendingOutgoing || call.ends_heard() == ends {
            assert!(
                Instant::now() < deadline,
                "round {round}: nothing places or ends the call; {:?}, {} ends",
                call.slot(),
                call.ends_heard() - ends
            );
            sleep(Duration::from_millis(10)).await;
        }
        // The peer's offer rings when the user's call failed first.
        call.callee.telepathy.end_call().await;
        // The app can still have the peer's offer to read, which must not cross the next call.
        let offer_id = OFFER + round;
        call.send(ScriptedControl::Withdraw { offer_id }).await;
        wait_for_log_line(
            &["ithdraw", &offer_id.to_string()],
            "the app has read all of this round",
        )
        .await;
        // An offer that rang only after the hang-up holds the slot until it is withdrawn.
        call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
        assert_eq!(call.ends_heard(), ends + 1);
    }
    call.shut_down().await;
}

/// The user sorts first and would give way to the peer's offer, and would then be alone
/// in that call.
#[tokio::test(flavor = "multi_thread")]
async fn a_crossing_offer_withdrawn_on_another_connection_is_not_answered() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let own_offer = call.place_call().await;
    let (_connection, mut send, _recv) =
        open_scripted_session(&call.endpoint, call.callee_id).await;
    let peer = call.caller.get_peer_id().to_string();
    send_scripted_control(&mut send, ScriptedControl::hello(OFFER)).await;
    wait_for_log_line(
        &["session_candidate_message_buffered", &peer],
        "the waiting session reads the offer",
    )
    .await;
    send_scripted_control(&mut send, ScriptedControl::Withdraw { offer_id: OFFER }).await;
    wait_for_log_line(
        &["session_candidate_offer_withdrawn", &peer],
        "the waiting session reads the withdrawal",
    )
    .await;

    call.send(ScriptedControl::hello(OFFER)).await;

    call.assert_silent().await;
    assert_eq!(call.slot(), CallSlotState::PendingOutgoing);
    call.send(ScriptedControl::hello_ack(own_offer)).await;
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    call.shut_down().await;
}

/// The peer hangs up while the app already sets up the audio for its offer.
#[tokio::test(flavor = "multi_thread")]
async fn a_crossing_offer_withdrawn_during_the_setup_is_not_answered() {
    for round in 0..40 {
        let (callee_key, caller_key) = ordered_keys();
        let gate = InputSampleRateGate::default();
        gate.release();
        let host = audio_host().with_input_sample_rate_gate(gate.clone());
        let mut call = ScriptedCall::connected_as(caller_key, callee_key, host).await;
        call.use_input_device(MOCK_DEVICE_ID).await;
        call.place_call().await;

        // The peer's offer waits on a second connection, which takes over with the user's
        // call. It finds both and takes either first.
        let (second, second_send, second_recv) = open_scripted_session_with(
            &call.endpoint,
            call.callee_id,
            ScriptedControl::hello(OFFER),
        )
        .await;
        let peer = call.caller.get_peer_id().to_string();
        wait_for_log_line(
            &["session_candidate_message_buffered", &peer],
            "the second connection waits with the offer",
        )
        .await;
        gate.hold();
        let first = std::mem::replace(&mut call.connection, second);
        call.send = second_send;
        call.recv = second_recv;
        first.close(0_u32.into(), b"the caller moved");
        call.wait_for_setup(MOCK_DEVICE_ID, 2).await;
        let offer = OFFER.to_string();
        let read = log_lines_containing(&["session_message_received", &peer, &offer]);
        let took_the_offer = !read.is_empty();

        call.withdraw_on_a_waiting_connection().await;
        gate.release();

        let next = read_scripted_control(&mut call.recv).await;
        let ScriptedControl::Hello { offer_id: own, .. } = next else {
            panic!("round {round}: the user's call must go on with its own offer: {next:?}");
        };
        call.send(ScriptedControl::hello_ack(own)).await;
        call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
            .await;
        call.shut_down().await;
        if took_the_offer {
            return;
        }
    }
    panic!("no round took the peer's offer first");
}

/// The peer hung up on its offer before it sent anything else on its new connection. Its
/// offer then arrives on the old one, next to the user's own call.
#[tokio::test(flavor = "multi_thread")]
async fn an_offer_withdrawn_before_it_crosses_is_not_answered() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let own = call.place_call().await;
    call.withdraw_on_a_waiting_connection().await;

    call.send(ScriptedControl::hello(OFFER)).await;
    call.send(ScriptedControl::hello_ack(own)).await;

    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    call.assert_silent().await;
    assert_eq!(call.slot(), CallSlotState::ActiveDirect);
    assert_eq!(call.ends_heard(), 0, "the user's own call goes on");
    call.shut_down().await;
}

/// A withdrawal ends a running call only if it names the offer that the call answered,
/// whichever connection it arrives on.
#[tokio::test(flavor = "multi_thread")]
async fn a_withdrawal_of_another_offer_leaves_a_running_call_alone() {
    let mut answered = ScriptedCall::connected_sorting_last().await;
    answered.send(ScriptedControl::hello(OFFER)).await;
    answered.prompts.wait_opened().await;
    answered.accept_prompt().await;
    // The peer never offered the call that the user placed.
    let mut placed = ScriptedCall::connected_sorting_last().await;
    let own = placed.place_call().await;
    placed.send(ScriptedControl::hello_ack(own)).await;
    placed
        .wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;

    for (call, offer_id) in [(&mut answered, OFFER + 1), (&mut placed, own)] {
        call.send(ScriptedControl::Withdraw { offer_id }).await;
        call.withdraw_waiting(offer_id).await;

        // Longer than a call that is told to end needs.
        sleep(Duration::from_secs(1)).await;
        assert_eq!(call.slot(), CallSlotState::ActiveDirect);
        assert_eq!(call.ends_heard(), 0);
    }
    answered
        .send(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;
    answered.hears_one_end().await;
    answered.shut_down().await;
    placed.shut_down().await;
}

/// An answer to an earlier offer says nothing about the call the user placed since.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_acceptance_leaves_the_call_the_user_placed_running() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let own = call.place_call().await;
    call.send(ScriptedControl::hello_ack(own)).await;
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;

    call.send(ScriptedControl::hello_ack(own + 1)).await;

    // Longer than a call that is told to end needs.
    sleep(Duration::from_secs(1)).await;
    assert_eq!(call.slot(), CallSlotState::ActiveDirect);
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}
