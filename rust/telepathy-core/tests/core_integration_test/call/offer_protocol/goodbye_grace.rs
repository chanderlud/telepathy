use super::{ScriptedCallee, call_ended, holds_within, next_offer, scripted_callee, slot_state};
use crate::harness::{
    ScriptedControl, call_state_snapshot, init_test_tracing, read_scripted_control,
    read_scripted_control_within, send_scripted_control, wait_for_connected,
};
use futures_util::SinkExt;
use std::time::Duration;
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::CallState;
use tokio::time::Instant;

/// A callee whose session stopped may be on its way back on another one, so the caller
/// keeps its offer for half a second before it tells the user.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_caller_gives_a_callee_whose_session_stopped_half_a_second() {
    /// `PENDING_OUTGOING_REPLACEMENT_GRACE` in `session/negotiation/mod.rs`.
    const REPLACEMENT_GRACE: Duration = Duration::from_millis(500);
    /// `GoodbyeReason::SessionStopped`.
    const SESSION_STOPPED: u32 = 0;
    init_test_tracing();
    let mut fixture = scripted_callee("Mirela Popescu", "Oluwaseun Adéyẹmí").await;
    let caller = &fixture.caller;
    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    next_offer(&mut fixture.recv).await;

    let stopped = Instant::now();
    let goodbye = ScriptedControl::Goodbye {
        reason: SESSION_STOPPED,
    };
    send_scripted_control(&mut fixture.send, goodbye).await;
    let ended = || call_ended(&fixture.caller_states).is_some();
    assert!(holds_within(ended, Duration::from_secs(5)).await);
    let waited = stopped.elapsed();
    let end = call_ended(&fixture.caller_states);
    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    let session_stopped = format!(
        "{} did not accept the call because the session was stopped",
        fixture.callee.nickname()
    );
    assert_eq!(end, Some((session_stopped, true)));
    assert!(
        waited >= REPLACEMENT_GRACE,
        "the offer ended after {waited:?}"
    );
}

/// No app answers an offer with a plain goodbye, and one that did not cross a hang-up of
/// the user is not left over from an earlier call either. It ends the offer.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_a_goodbye_that_crossed_nothing_ends_the_offer() {
    /// `GoodbyeReason::None`.
    const HUNG_UP: u32 = 3;
    init_test_tracing();
    let mut fixture = scripted_callee("Þórdís Björnsdóttir", "Rangi Parata").await;
    let caller = &fixture.caller;
    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    next_offer(&mut fixture.recv).await;

    send_scripted_control(
        &mut fixture.send,
        ScriptedControl::Goodbye { reason: HUNG_UP },
    )
    .await;
    let ended = || call_ended(&fixture.caller_states).is_some();
    let ended_at_once = holds_within(ended, Duration::from_secs(5)).await;
    let end = call_ended(&fixture.caller_states);
    caller.telepathy.end_call().await;
    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert!(
        ended_at_once,
        "the offer waits on after the callee's goodbye"
    );
    let not_accepted = format!("{} did not accept the call", fixture.callee.nickname());
    assert_eq!(end, Some((not_accepted, true)));
}

/// The app leaves a call over a message it cannot read, which it tells the peer with a
/// goodbye, and the user calls again at once. Returns the id of the next offer.
async fn redial_after_an_unreadable_message(fixture: &mut ScriptedCallee) -> u64 {
    let caller = &fixture.caller;
    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    let offer_id = next_offer(&mut fixture.recv).await;
    send_scripted_control(&mut fixture.send, ScriptedControl::hello_ack(offer_id)).await;
    wait_for_connected(&fixture.caller_states, "the call").await;
    let no_message_has_this_tag = tokio_util::bytes::Bytes::from_static(&[0xff; 4]);
    fixture.send.send(no_message_has_this_tag).await.unwrap();
    let idle = || slot_state(caller) == CallSlotState::Idle;
    assert!(
        holds_within(idle, Duration::from_secs(5)).await,
        "the unreadable message ends the call"
    );

    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    next_offer(&mut fixture.recv).await
}

/// The peer left the call in the same moment as the app, with the first of `goodbyes`. That
/// goodbye arrives during the user's next call, which neither it nor one more may end
/// before the peer's answer.
async fn the_next_call_starts_after_crossing_goodbyes(goodbyes: &[u32]) {
    init_test_tracing();
    let mut fixture = scripted_callee("Madis Kõiv", "Thandiwe Mokoena").await;
    let next_offer_id = redial_after_an_unreadable_message(&mut fixture).await;
    for &reason in goodbyes {
        send_scripted_control(&mut fixture.send, ScriptedControl::Goodbye { reason }).await;
    }
    send_scripted_control(&mut fixture.send, ScriptedControl::hello_ack(next_offer_id)).await;
    let caller = &fixture.caller;
    let active = || slot_state(caller) == CallSlotState::ActiveDirect;
    let answered = holds_within(active, Duration::from_secs(5)).await;
    let slot = slot_state(caller);
    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert!(
        answered,
        "the next call must start when the peer answers it, and its slot is {slot:?}"
    );
}

/// A released callee whose user accepted answers with a goodbye alone when its setup
/// fails. The user has to read the reason of the last of `goodbyes` long before the offer's
/// deadline, and the callee hears that the caller gave the offer up.
async fn the_next_call_ends_with_the_reason_of_its_last_goodbye(goodbyes: &[u32], because: &str) {
    init_test_tracing();
    let mut fixture = scripted_callee("Aroha Ngata", "Lindiwe Dlamini").await;
    let offer_id = redial_after_an_unreadable_message(&mut fixture).await;
    for &reason in goodbyes {
        send_scripted_control(&mut fixture.send, ScriptedControl::Goodbye { reason }).await;
    }
    let given_up = read_scripted_control(&mut fixture.recv).await;
    let ends = || {
        call_state_snapshot(&fixture.caller_states)
            .into_iter()
            .filter_map(|state| match state {
                CallState::CallEnded(message, remote) => Some((message, remote)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let ended = holds_within(|| ends().len() == 2, Duration::from_secs(5)).await;
    let ends = ends();
    fixture.caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert_eq!(given_up, ScriptedControl::Withdraw { offer_id });
    assert!(ended, "the goodbye must end the next call, got {ends:?}");
    let not_accepted = format!(
        "{} did not accept the call because of {because}",
        fixture.callee.nickname()
    );
    assert_eq!(ends[1], (not_accepted, true));
}

#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_13_a_goodbye_that_crosses_the_error_goodbye_leaves_the_next_call_ringing() {
    /// `GoodbyeReason::None`.
    const HUNG_UP: u32 = 3;
    the_next_call_starts_after_crossing_goodbyes(&[HUNG_UP]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_an_error_goodbye_that_crosses_ours_leaves_the_next_call_ringing() {
    /// `GoodbyeReason::Error`.
    const ERROR: u32 = 2;
    the_next_call_starts_after_crossing_goodbyes(&[ERROR]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_a_device_goodbye_that_crosses_ours_leaves_the_next_call_ringing() {
    /// `GoodbyeReason::AudioDeviceError`.
    const DEVICE_FAILED: u32 = 1;
    the_next_call_starts_after_crossing_goodbyes(&[DEVICE_FAILED]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_an_error_goodbye_that_answers_the_next_call_ends_it_with_its_reason() {
    /// `GoodbyeReason::Error`.
    const ERROR: u32 = 2;
    the_next_call_ends_with_the_reason_of_its_last_goodbye(&[ERROR], "an unexpected problem").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_a_device_goodbye_that_answers_the_next_call_ends_it_with_its_reason() {
    /// `GoodbyeReason::AudioDeviceError`.
    const DEVICE_FAILED: u32 = 1;
    let because = "an audio device problem";
    the_next_call_ends_with_the_reason_of_its_last_goodbye(&[DEVICE_FAILED], because).await;
}

/// The callee's answer can be a second goodbye, behind the one for the previous call.
/// It is no answer that keeps the call, so both wait for one until the first deadline.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_two_goodbyes_ahead_of_the_answer_leave_the_next_call_ringing() {
    /// `GoodbyeReason::Error`.
    const ERROR: u32 = 2;
    /// `GoodbyeReason::AudioDeviceError`.
    const DEVICE_FAILED: u32 = 1;
    the_next_call_starts_after_crossing_goodbyes(&[ERROR, DEVICE_FAILED]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_two_goodbyes_and_no_answer_end_the_next_call_with_the_later_reason() {
    /// `GoodbyeReason::Error`.
    const ERROR: u32 = 2;
    /// `GoodbyeReason::AudioDeviceError`.
    const DEVICE_FAILED: u32 = 1;
    let because = "an audio device problem";
    the_next_call_ends_with_the_reason_of_its_last_goodbye(&[ERROR, DEVICE_FAILED], because).await;
}

/// A peer that says goodbye again and again cannot keep the offer waiting. The wait of the
/// first goodbye ends while later ones still arrive.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_more_goodbyes_do_not_extend_the_wait_of_the_first() {
    /// `GoodbyeReason::Error`.
    const ERROR: u32 = 2;
    init_test_tracing();
    let mut fixture = scripted_callee("Tuğba Yıldız", "Oluwaseun Okonkwo").await;
    let offer_id = redial_after_an_unreadable_message(&mut fixture).await;
    let mut given_up = None;
    // Each goodbye comes well inside the wait that the one before it would start.
    for _ in 0..10 {
        send_scripted_control(
            &mut fixture.send,
            ScriptedControl::Goodbye { reason: ERROR },
        )
        .await;
        given_up =
            read_scripted_control_within(&mut fixture.recv, Duration::from_millis(200)).await;
        if given_up.is_some() {
            break;
        }
    }
    fixture.caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert_eq!(given_up, Some(ScriptedControl::Withdraw { offer_id }));
}

/// The goodbye was the one for the previous call after all, and the callee's user accepts
/// the offer after the caller has given it up. The callee must neither ring on nor stay
/// in a call that the caller is not in.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_a_caller_that_gives_up_after_a_held_goodbye_tells_the_callee() {
    /// `GoodbyeReason::Error`.
    const ERROR: u32 = 2;
    /// `GoodbyeReason::None`.
    const HUNG_UP: u32 = 3;
    init_test_tracing();
    let mut fixture = scripted_callee("Ingrid Sæther", "Babajide Adeyemi").await;
    let offer_id = redial_after_an_unreadable_message(&mut fixture).await;
    send_scripted_control(
        &mut fixture.send,
        ScriptedControl::Goodbye { reason: ERROR },
    )
    .await;

    let given_up = read_scripted_control(&mut fixture.recv).await;
    send_scripted_control(&mut fixture.send, ScriptedControl::hello_ack(offer_id)).await;
    let late_answer_heard = read_scripted_control(&mut fixture.recv).await;
    let slot = slot_state(&fixture.caller);
    fixture.caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert_eq!(given_up, ScriptedControl::Withdraw { offer_id });
    assert_eq!(
        late_answer_heard,
        ScriptedControl::Goodbye { reason: HUNG_UP }
    );
    assert_eq!(slot, CallSlotState::Idle);
}
