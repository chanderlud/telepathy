use super::{
    ACCEPTANCE_WINDOW, OFFER, PROMPTLY, SESSION_REPLACED, ScriptedCall, audio_host, ordered_keys,
};
use crate::harness::{
    InputSampleRateGate, MOCK_DEVICE_ID, OutputOpenGate, ScriptedControl, ScriptedRejectReason,
    call_state_snapshot, read_scripted_control, read_scripted_control_within, wait_for_connected,
    wait_for_log_line,
};
use std::time::Duration;
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::CallState;
use tokio::time::{Instant, sleep};

/// The callee was still opening its devices, so it had not answered the caller yet.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_accepted_on_a_replaced_session_waits_for_its_offer() {
    let (mut call, setup) = ScriptedCall::setting_up().await;
    call.replace_session().await;
    setup.release();
    call.wait_for_slot(CallSlotState::AwaitingRedrive, PROMPTLY)
        .await;

    call.send(ScriptedControl::hello(OFFER)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER)
    );
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    assert_eq!(call.prompts_opened(), 1);
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_accepted_on_a_lost_session_ends_once_when_nobody_redrives_it() {
    for replaced in [true, false] {
        let (mut call, setup) = ScriptedCall::setting_up().await;
        if replaced {
            call.replace_session().await;
        } else {
            // Closing the endpoint waits until the callee knows, so its answer fails.
            call.endpoint.close().await;
        }
        setup.release();
        call.wait_for_slot(CallSlotState::AwaitingRedrive, PROMPTLY)
            .await;
        assert_eq!(call.ends_heard(), 0);

        call.wait_for_slot(CallSlotState::Idle, ACCEPTANCE_WINDOW + PROMPTLY)
            .await;
        call.hears_one_end().await;
        call.shut_down().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_accepted_call_ends_once_when_its_contact_is_removed_during_setup() {
    let (call, setup) = ScriptedCall::setting_up().await;

    call.callee.telepathy.stop_session(&call.caller).await;
    setup.release();

    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.hears_one_end().await;
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_accepted_call_ends_once_at_shutdown_during_setup() {
    let (call, setup) = ScriptedCall::setting_up().await;

    tokio::join!(call.callee.telepathy.shutdown(), async {
        // The shutdown has drained the sessions once the caller's is gone.
        let caller = call.caller.get_peer_id();
        while call.callee.telepathy.session_id(&caller).await.is_some() {
            sleep(Duration::from_millis(10)).await;
        }
        setup.release();
    });

    assert_eq!(call.slot(), CallSlotState::Idle);
    call.hears_one_end().await;
    call.endpoint.close().await;
}

/// The frontend shows the accepted call, so it cannot show a prompt for another one.
#[tokio::test(flavor = "multi_thread")]
async fn another_offer_is_refused_while_the_accepted_call_still_connects() {
    let (mut call, setup) = ScriptedCall::setting_up().await;
    call.replace_session().await;

    call.send(ScriptedControl::hello(OFFER + 1)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Busy {
            offer_id: OFFER + 1
        }
    );
    setup.release();
    call.send(ScriptedControl::hello(OFFER)).await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER)
    );
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    assert_eq!(call.prompts_opened(), 1);
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

/// The call on the replaced session takes longer to stop than the offer on the new
/// session waits for it.
#[tokio::test(flavor = "multi_thread")]
async fn an_offer_that_waits_too_long_for_the_replaced_sessions_call_hears_busy() {
    /// `SUPERSEDED_CALL_RELEASE_TIMEOUT` in `session/negotiation/incoming/claim.rs`.
    const RELEASE_WAIT: Duration = Duration::from_secs(2);
    let closing = OutputOpenGate::default();
    let mut call =
        ScriptedCall::accepted_with(audio_host().with_input_close_gate(closing.clone())).await;
    wait_for_connected(&call.states, "the call whose microphone will close").await;
    call.replace_session().await;
    let entered = closing.clone();
    tokio::task::spawn_blocking(move || entered.wait_until_entered())
        .await
        .unwrap();

    call.send(ScriptedControl::hello(OFFER)).await;
    let offered = Instant::now();
    let answer = read_scripted_control_within(&mut call.recv, RELEASE_WAIT + PROMPTLY).await;
    let waited = offered.elapsed();
    closing.release();

    assert_eq!(answer, Some(ScriptedControl::Busy { offer_id: OFFER }));
    assert!(
        waited >= RELEASE_WAIT - Duration::from_millis(200),
        "the offer waits for the call before it hears busy: {waited:?}"
    );
    call.shut_down().await;
}

/// The hang-up lands while no session with the caller listens for it: the old one is
/// still opening devices and the caller has not sent its offer on the new one.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_during_setup_on_a_replaced_session_ends_the_call() {
    let (mut call, setup) = ScriptedCall::setting_up().await;
    call.replace_session().await;

    call.hang_up_while(|| setup.release()).await;

    call.replay_asks_again().await;
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

/// The user accepted shortly before the prompt expired. Every round would lose to the
/// passed deadline half the time if it still applied.
#[tokio::test(flavor = "multi_thread")]
async fn an_accepted_offer_outlives_the_deadline_of_its_prompt() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    let offered_at = Instant::now();
    call.prompts.wait_opened().await;
    tokio::time::sleep_until(offered_at + ACCEPTANCE_WINDOW - Duration::from_secs(2)).await;
    call.accept_prompt().await;
    call.lose_session(SESSION_REPLACED).await;
    tokio::time::sleep_until(offered_at + ACCEPTANCE_WINDOW + Duration::from_millis(100)).await;

    for _ in 0..10 {
        call.replace_session().await;
        call.send(ScriptedControl::hello(OFFER)).await;
        assert_eq!(
            read_scripted_control(&mut call.recv).await,
            ScriptedControl::hello_ack(OFFER)
        );
        call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
            .await;
        call.lose_session(SESSION_REPLACED).await;
    }
    assert_eq!(call.prompts_opened(), 1);
    call.shut_down().await;
}

/// The callee has not answered the caller yet, so the caller hears a decline and the
/// microphone never opens.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_during_setup_declines_the_accepted_offer() {
    let (mut call, setup) = ScriptedCall::setting_up().await;

    call.hang_up_while(|| setup.release()).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Reject {
            offer_id: OFFER,
            reason: ScriptedRejectReason::Declined,
        }
    );
    call.assert_no_audio_opened();
    assert_eq!(call.ends_heard(), 0);
    call.replay_asks_again().await;
    call.shut_down().await;
}

/// The first session's setup keeps the device, so the session that takes the accepted
/// offer over waits for it until its own setup runs out of time.
#[tokio::test(flavor = "multi_thread")]
async fn a_setup_that_waits_too_long_ends_the_accepted_call_as_unanswered() {
    let (mut call, setup) = ScriptedCall::setting_up().await;
    call.replace_session().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    wait_for_log_line(
        &[
            "accepted_answer_transferred",
            &call.caller.get_peer_id().to_string(),
        ],
        "the new session takes the accepted offer over",
    )
    .await;
    let taken_over = Instant::now();

    let answer = read_scripted_control_within(&mut call.recv, ACCEPTANCE_WINDOW + PROMPTLY).await;
    let answered_after = taken_over.elapsed();
    setup.release();
    assert_eq!(
        answer,
        Some(ScriptedControl::Reject {
            offer_id: OFFER,
            reason: ScriptedRejectReason::Unanswered,
        })
    );
    assert!(
        answered_after >= ACCEPTANCE_WINDOW - Duration::from_millis(500),
        "a setup without a prompt gets a whole offer window: {answered_after:?}"
    );
    call.hears_one_end().await;
    let states = call_state_snapshot(&call.states);
    assert!(
        matches!(
            states.as_slice(),
            [CallState::CallEnded(message, false)] if message == "The connection timed out"
        ),
        "the user hears that the call timed out: {states:?}"
    );
    assert_eq!(call.slot(), CallSlotState::Idle);
    call.assert_no_audio_opened();
    call.shut_down().await;
}

/// The new session has taken the accepted offer over when the user hangs up.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_during_setup_declines_the_offer_a_new_session_took_over() {
    let (mut call, setup) = ScriptedCall::setting_up().await;
    call.replace_session().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    wait_for_log_line(
        &[
            "accepted_answer_transferred",
            &call.caller.get_peer_id().to_string(),
        ],
        "the new session takes the accepted offer over",
    )
    .await;

    call.hang_up_while(|| setup.release()).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Reject {
            offer_id: OFFER,
            reason: ScriptedRejectReason::Declined,
        }
    );
    call.assert_no_audio_opened();
    assert_eq!(call.prompts_opened(), 1);
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

/// The new session's setup still waits for the microphone when the user hangs up, so the
/// decline cannot wait for that setup either.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_while_the_new_sessions_setup_waits_declines_the_offer() {
    let (mut call, setup) = ScriptedCall::setting_up().await;
    call.replace_session().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    wait_for_log_line(
        &[
            "accepted_answer_transferred",
            &call.caller.get_peer_id().to_string(),
        ],
        "the new session takes the accepted offer over",
    )
    .await;

    let (_, answer) = tokio::join!(
        call.callee.telepathy.end_call(),
        read_scripted_control_within(&mut call.recv, PROMPTLY)
    );
    setup.release();

    let declined = ScriptedControl::Reject {
        offer_id: OFFER,
        reason: ScriptedRejectReason::Declined,
    };
    assert_eq!(answer, Some(declined));
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

/// The old session's setup fails after the new one has taken the call over.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_setup_on_a_replaced_session_leaves_the_call_to_the_new_one() {
    let (mut call, setup) = ScriptedCall::connected_with_setup_gate().await;
    call.use_input_device(MOCK_DEVICE_ID).await;
    call.callee
        .telepathy
        .start_call(&call.caller)
        .await
        .unwrap();
    call.wait_for_setup(MOCK_DEVICE_ID, 1).await;
    let old_session = call
        .callee
        .telepathy
        .session_id(&call.caller.get_peer_id())
        .await
        .unwrap();
    call.replace_session().await;

    setup.release_failing_one();
    wait_for_log_line(
        &["session_cleaned_up", &old_session.to_string()],
        "the replaced session ends after its setup failed",
    )
    .await;
    let offer_id = call.read_offer().await;
    call.send(ScriptedControl::hello_ack(offer_id)).await;

    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    assert_eq!(call.ends_heard(), 0, "the call is live on the new session");
    call.shut_down().await;
}

/// The caller hangs up on a new connection while the callee still sets up the call.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_on_a_waiting_connection_ends_the_setup() {
    let (callee_key, caller_key) = ordered_keys();
    let gate = InputSampleRateGate::default();
    let host = audio_host().with_input_sample_rate_gate(gate.clone());
    let mut call = ScriptedCall::connected_as(caller_key, callee_key, host).await;
    call.use_input_device(MOCK_DEVICE_ID).await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.prompts.accept();
    call.wait_for_setup(MOCK_DEVICE_ID, 1).await;

    call.withdraw_on_a_waiting_connection().await;
    gate.release();

    call.hears_one_end().await;
    call.assert_no_audio_opened();
    call.shut_down().await;
}

/// The caller hangs up on a new connection after the callee answered on the old one, which
/// stays open. The callee's speaker is still opening, or the call already runs.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_on_a_waiting_connection_ends_an_answered_call() {
    for running in [false, true] {
        let (callee_key, caller_key) = ordered_keys();
        let gate = OutputOpenGate::default();
        let host = audio_host().with_output_open_gate(gate.clone());
        let mut call = ScriptedCall::connected_as(caller_key, callee_key, host).await;
        call.send(ScriptedControl::hello(OFFER)).await;
        call.prompts.wait_opened().await;
        call.prompts.accept();
        let opening = gate.clone();
        tokio::task::spawn_blocking(move || opening.wait_until_entered())
            .await
            .unwrap();
        let connected =
            |call: &ScriptedCall| call.count(|state| matches!(state, CallState::Connected));
        if running {
            gate.release();
            let deadline = Instant::now() + PROMPTLY;
            while connected(&call) == 0 {
                assert!(Instant::now() < deadline, "the call must connect");
                sleep(Duration::from_millis(10)).await;
            }
        }

        call.withdraw_on_a_waiting_connection().await;

        // The call ends while its speaker still opens.
        call.hears_one_end().await;
        gate.release();
        call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
        assert_eq!(connected(&call), usize::from(running));
        if !running {
            let sent =
                tokio::time::timeout(Duration::from_millis(500), call.connection.read_datagram())
                    .await;
            assert!(
                sent.is_err(),
                "no sound may reach a caller that left: {sent:?}"
            );
        }
        call.shut_down().await;
    }
}
