use super::{ACCEPTANCE_WINDOW, PROMPTLY, ScriptedCall, audio_host, ordered_keys};
use crate::harness::{
    CallbackSpec, Gate, InputSampleRateGate, MOCK_DEVICE_ID, ManagerLifecycle,
    STALE_INPUT_DEVICE_ID, ScriptedControl, ScriptedRecv, log_lines_containing, observe,
    open_scripted_session, read_scripted_control, wait_for_log_line_count,
};
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::ManagerState;
use tokio::time::{Instant, sleep};

/// Checks that the user's own unanswered call ends once when `end` ends it.
async fn assert_unanswered_call_ends_once(end: impl AsyncFnOnce(&mut ScriptedCall, u64)) {
    let mut call = ScriptedCall::connected().await;
    let offer_id = call.place_call().await;

    end(&mut call, offer_id).await;

    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.hears_one_end().await;
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_call_ends_once_after_a_malformed_frame() {
    assert_unanswered_call_ends_once(async |call, _| {
        let unknown_message = tokio_util::bytes::Bytes::from_static(&[0xff; 4]);
        futures_util::SinkExt::send(&mut call.send, unknown_message)
            .await
            .unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_call_ends_once_after_an_invalid_answer() {
    assert_unanswered_call_ends_once(async |call, offer_id| {
        call.send(ScriptedControl::HelloAck {
            sample_rate: 0,
            codec_enabled: true,
            vbr: true,
            residual_bits: 5.0,
            offer_id,
        })
        .await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_call_ends_once_when_its_contact_is_removed() {
    assert_unanswered_call_ends_once(async |call, _| {
        call.callee.telepathy.stop_session(&call.caller).await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_call_ends_once_at_shutdown() {
    assert_unanswered_call_ends_once(async |call, _| {
        call.callee.telepathy.shutdown().await;
    })
    .await;
}

/// The peer must hear nothing, because an older app that is dialing ends its own call on
/// a withdrawal it does not know.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_ended_before_its_offer_was_sent_says_nothing_to_the_peer() {
    let (mut call, setup) = ScriptedCall::connected_with_setup_gate().await;
    call.use_input_device(MOCK_DEVICE_ID).await;
    call.callee
        .telepathy
        .start_call(&call.caller)
        .await
        .unwrap();
    call.wait_for_setup(MOCK_DEVICE_ID, 1).await;

    call.callee.telepathy.end_call().await;
    setup.release();

    call.assert_silent().await;
    call.place_call().await;
    call.shut_down().await;
}

/// The microphone disappears, so the replacement cannot place the call again. The peer
/// still has the offer from the first session.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_the_replacement_cannot_place_again_is_withdrawn() {
    let mut call = ScriptedCall::connected().await;
    let offer_id = call.place_call().await;
    call.use_input_device(STALE_INPUT_DEVICE_ID).await;

    call.replace_session().await;

    call.hears_one_end().await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Withdraw { offer_id }
    );
    call.shut_down().await;
}

/// The microphone is gone before any session sends the offer. The peer never heard of the
/// call, so it hears nothing of its end either.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_no_session_offered_is_not_withdrawn() {
    let mut call = ScriptedCall::connected().await;
    call.use_input_device(STALE_INPUT_DEVICE_ID).await;

    let caller = &call.callee.telepathy;
    caller.start_call(&call.caller).await.unwrap();

    call.hears_one_end().await;
    call.assert_silent().await;
    call.shut_down().await;
}

/// The same when the user hangs up while the replacement waits for the microphone. The peer
/// hears of it once.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_while_the_replacement_loses_the_microphone_is_sent_once() {
    let (caller_key, callee_key) = ordered_keys();
    let gate = InputSampleRateGate::default();
    gate.release();
    let host = audio_host().with_input_sample_rate_gate(gate.clone());
    let mut call = ScriptedCall::connected_as(caller_key, callee_key, host).await;
    call.use_input_device(MOCK_DEVICE_ID).await;
    let offer_id = call.place_call().await;
    gate.hold();
    call.replace_session().await;
    call.wait_for_setup(MOCK_DEVICE_ID, 2).await;

    call.callee.telepathy.end_call().await;
    gate.release_failing_one();

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Withdraw { offer_id }
    );
    call.assert_silent().await;
    call.shut_down().await;
}

/// No session learns whether the peer read the withdrawal, so each one sends it until the
/// peer's prompt has expired.
#[tokio::test(flavor = "multi_thread")]
async fn every_new_session_withdraws_an_offer_the_peer_may_still_ring_for() {
    let mut call = ScriptedCall::connected().await;
    let offer_id = call.place_call().await;
    call.callee.telepathy.end_call().await;
    let hung_up_at = Instant::now();
    let withdrawal = ScriptedControl::Withdraw { offer_id };
    assert_eq!(read_scripted_control(&mut call.recv).await, withdrawal);

    for session in 2..=5 {
        call.replace_session().await;
        assert_eq!(
            read_scripted_control(&mut call.recv).await,
            withdrawal,
            "session {session} tells the peer first"
        );
        call.assert_silent().await;
    }
    assert!(
        hung_up_at.elapsed() < ACCEPTANCE_WINDOW,
        "the peer still rings"
    );

    sleep(ACCEPTANCE_WINDOW.saturating_sub(hung_up_at.elapsed())).await;
    call.replace_session().await;
    call.assert_silent().await;
    assert_eq!(call.ends_heard(), 0, "the user knows of an own hang-up");
    call.shut_down().await;
}

/// The session never returns to its idle loop, so its last step must send the withdrawal.
/// Nothing observes when the negotiation ends, so a round in which it sent the withdrawal
/// itself is discarded.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_during_the_sessions_last_read_error_is_still_sent() {
    for _ in 0..20 {
        let gave_up = log_lines_containing(&["session_error_critical"]).len();
        let negotiation_sent_it =
            log_lines_containing(&["end_call_notified_waiting_hello_ack"]).len();
        let mut call = ScriptedCall::connected().await;
        let offer_id = call.place_call().await;

        // The app refuses this frame's length, which ends the session with a critical
        // error. The scripted writer would add a length of its own.
        call.send
            .get_mut()
            .write_all(&[0xff; 8])
            .await
            .expect("write a length the app refuses");
        sleep(Duration::from_millis(50)).await;
        call.callee.telepathy.end_call().await;

        wait_for_log_line_count(
            &["session_error_critical"],
            gave_up + 1,
            "the app gives up on the session",
        )
        .await;
        if log_lines_containing(&["end_call_notified_waiting_hello_ack"]).len()
            > negotiation_sent_it
        {
            call.shut_down().await;
            continue;
        }

        assert_eq!(call.slot(), CallSlotState::Idle);
        assert_eq!(
            read_until_the_stream_ends(&mut call.recv, PROMPTLY).await,
            Some(ScriptedControl::Withdraw { offer_id }),
            "the ending session still tells the peer"
        );
        assert_eq!(call.ends_heard(), 0, "the user knows of the own hang-up");
        call.shut_down().await;
        return;
    }
    panic!("the hang-up never landed in the moment the session gave up");
}

/// The next message the app sent other than a keepalive, or None once its stream has ended or
/// the time has passed.
async fn read_until_the_stream_ends(
    recv: &mut ScriptedRecv,
    within: Duration,
) -> Option<ScriptedControl> {
    use futures_util::StreamExt;
    use speedy::Readable;

    tokio::time::timeout(within, async {
        loop {
            let frame = recv.next().await?.ok()?;
            let control =
                ScriptedControl::read_from_buffer(&frame[..]).expect("decode a control message");
            if control == ScriptedControl::KeepAlive {
                continue;
            }
            return Some(control);
        }
    })
    .await
    .ok()
    .flatten()
}

/// The manager restarts twice. A hang-up between the two restarts still reaches the peer
/// after the second one.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_restart_repeats_a_hang_up_of_the_second_iteration() {
    let mut call = ScriptedCall::connected().await;
    let first = call.place_call().await;
    call.callee.telepathy.end_call().await;
    call.callee.telepathy.restart_manager().await.unwrap();

    let session = open_scripted_session(&call.endpoint, call.callee_id).await;
    (call.connection, call.send, call.recv) = session;
    let caller = call.caller.get_peer_id();
    let deadline = Instant::now() + PROMPTLY;
    while call.callee.telepathy.session_id(&caller).await.is_none() {
        assert!(Instant::now() < deadline, "the app has no session again");
        sleep(Duration::from_millis(10)).await;
    }
    let second = call.place_call().await;
    call.callee.telepathy.end_call().await;
    call.callee.telepathy.restart_manager().await.unwrap();

    let (_connection, _send, mut recv) =
        open_scripted_session(&call.endpoint, call.callee_id).await;
    // The peer can still ring for the first offer too, which is then withdrawn first.
    let mut told = read_scripted_control(&mut recv).await;
    if told == (ScriptedControl::Withdraw { offer_id: first }) {
        told = read_scripted_control(&mut recv).await;
    }
    assert_eq!(told, ScriptedControl::Withdraw { offer_id: second });
    call.shut_down().await;
}

/// The user hangs up and saves new network settings, which restarts the manager. The peer may
/// not have read the withdrawal before its connection failed.
#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_manager_repeats_the_hang_up() {
    let mut call = ScriptedCall::connected().await;
    let offer_id = call.place_call().await;
    call.callee.telepathy.end_call().await;

    call.callee.telepathy.restart_manager().await.unwrap();
    let (_connection, _send, mut recv) =
        open_scripted_session(&call.endpoint, call.callee_id).await;

    assert_eq!(
        read_scripted_control(&mut recv).await,
        ScriptedControl::Withdraw { offer_id }
    );
    call.shut_down().await;
}

/// The user hangs up, saves new network settings and deletes the contact while the manager
/// restarts. A contact that is added again hears nothing of the earlier call.
#[tokio::test(flavor = "multi_thread")]
async fn a_contact_deleted_during_a_restart_hears_of_no_earlier_hang_up() {
    let (caller_key, callee_key) = ordered_keys();
    let restarting = Gate::default();
    let callbacks = CallbackSpec {
        lifecycle: ManagerLifecycle::Restartable,
        manager_state: Some(observe({
            let restarting = restarting.clone();
            let starts = AtomicUsize::new(0);
            move |state| {
                let restarts =
                    matches!(state, ManagerState::Starting) && starts.fetch_add(1, Relaxed) > 0;
                let restarting = restarting.clone();
                Box::pin(async move {
                    if restarts {
                        restarting.pass().await;
                    }
                })
            }
        })),
        ..Default::default()
    };
    let mut call =
        ScriptedCall::connected_with_callbacks(caller_key, callee_key, audio_host(), callbacks)
            .await;
    call.place_call().await;
    call.callee.telepathy.end_call().await;

    let delete_the_contact = async {
        restarting.wait_entered().await;
        call.callee.telepathy.stop_session(&call.caller).await;
        restarting.release();
    };
    let (restarted, ()) = tokio::join!(call.callee.telepathy.restart_manager(), delete_the_contact);
    restarted.unwrap();
    call.callee.telepathy.update_contact(&call.caller);
    let session = open_scripted_session(&call.endpoint, call.callee_id).await;
    (call.connection, call.send, call.recv) = session;

    call.assert_silent().await;
    call.shut_down().await;
}

/// The user hangs up and quits while a new session is about to place the call again. The peer
/// rings for the offer that the first session sent.
#[tokio::test(flavor = "multi_thread")]
async fn quitting_right_after_a_hang_up_still_tells_the_peer() {
    let (caller_key, callee_key) = ordered_keys();
    let gate = InputSampleRateGate::default();
    gate.release();
    let host = audio_host().with_input_sample_rate_gate(gate.clone());
    let mut call = ScriptedCall::connected_as(caller_key, callee_key, host).await;
    call.use_input_device(MOCK_DEVICE_ID).await;
    let offer_id = call.place_call().await;
    gate.hold();
    call.replace_session().await;
    call.wait_for_setup(MOCK_DEVICE_ID, 2).await;

    call.callee.telepathy.end_call().await;
    let peer = call.caller.get_peer_id();
    let release_once_stopped = async {
        while call.callee.telepathy.session_id(&peer).await.is_some() {
            sleep(Duration::from_millis(5)).await;
        }
        gate.release();
    };
    let ((), (), told) = tokio::join!(
        call.callee.telepathy.shutdown(),
        release_once_stopped,
        read_scripted_control(&mut call.recv),
    );

    assert_eq!(told, ScriptedControl::Withdraw { offer_id });
    call.endpoint.close().await;
}
