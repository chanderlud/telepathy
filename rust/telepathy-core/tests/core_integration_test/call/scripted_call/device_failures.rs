use super::{HUNG_UP, OFFER, PROMPTLY, ScriptedCall, audio_host};
use crate::harness::{
    CallbackCapturingAudioHost, MOCK_DEVICE_ID, STALE_INPUT_DEVICE_ID, ScriptedControl,
    StreamErrorProbe, read_scripted_control, simulated_stream_error,
};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use telepathy_core::engine::call::slot::CallSlotState;
use tokio::time::{Instant, sleep};

/// The microphone fails during a call, so the app ends the call with a goodbye that says
/// so, which the peer has read.
async fn call_ended_by_a_failed_microphone() -> ScriptedCall {
    /// `GoodbyeReason::AudioDeviceError`.
    const DEVICE_FAILED: u32 = 1;
    let microphone = StreamErrorProbe::new();
    let host = CallbackCapturingAudioHost::new(microphone.clone(), StreamErrorProbe::new());
    let mut call = ScriptedCall::accepted_with(host).await;
    let opened = Instant::now() + PROMPTLY;
    while !microphone.captured() {
        assert!(Instant::now() < opened, "the call opens the microphone");
        sleep(Duration::from_millis(10)).await;
    }

    microphone.trigger(simulated_stream_error("the microphone was unplugged"));
    let device_failed = ScriptedControl::Goodbye {
        reason: DEVICE_FAILED,
    };
    assert_eq!(read_scripted_control(&mut call.recv).await, device_failed);
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call
}

/// The callee has answered when its speaker cannot be opened. The caller is in the call,
/// so it hears a goodbye with the reason, and the user hears of the failure once.
#[tokio::test(flavor = "multi_thread")]
async fn a_callee_whose_speaker_fails_after_its_answer_says_goodbye_with_the_reason() {
    /// `GoodbyeReason::AudioDeviceError`.
    const DEVICE_FAILED: u32 = 1;
    let host = audio_host();
    let speaker_fails = Arc::clone(&host.fail_output_synchronously);
    speaker_fails.store(true, Relaxed);
    let mut call = ScriptedCall::connected_with(host).await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    call.prompts.accept();

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER)
    );
    let device_failed = ScriptedControl::Goodbye {
        reason: DEVICE_FAILED,
    };
    assert_eq!(read_scripted_control(&mut call.recv).await, device_failed);
    call.hears_one_end().await;
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    // The session goes on, and the next offer asks the user again.
    speaker_fails.store(false, Relaxed);
    call.send(ScriptedControl::hello(OFFER + 1)).await;
    call.prompts.wait_opened_count(2).await;
    call.shut_down().await;
}

/// The peer hung up in the moment the app ended the call over its microphone, and the
/// peer's goodbye arrives during the user's next call.
#[tokio::test(flavor = "multi_thread")]
async fn a_goodbye_that_crosses_a_device_failure_leaves_the_next_call_ringing() {
    let mut call = call_ended_by_a_failed_microphone().await;
    let next_offer = call.place_call().await;
    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    call.send(ScriptedControl::hello_ack(next_offer)).await;
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    call.shut_down().await;
}

/// The peer called again at once and took the app's goodbye for the answer to its new
/// offer. It gives that offer up with a withdrawal, while the app still asks the user.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_a_prompt_closes_when_the_caller_gives_up_after_the_apps_goodbye() {
    const NEXT_OFFER: u64 = OFFER + 1;
    let mut call = call_ended_by_a_failed_microphone().await;
    call.send(ScriptedControl::hello(NEXT_OFFER)).await;
    call.prompts.wait_opened_count(2).await;

    call.send(ScriptedControl::Withdraw {
        offer_id: NEXT_OFFER,
    })
    .await;

    call.prompts.wait_cancelled().await;
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.assert_silent().await;
    assert_eq!(call.ends_heard(), 1, "only the first call ended");
    call.shut_down().await;
}

/// The callee answered the offer with a goodbye, because its microphone was gone. A
/// withdrawal of that offer, which a caller sends when it gives the offer up, finds
/// nothing to end and leaves the session as it was.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_a_withdrawal_after_the_callees_goodbye_changes_nothing() {
    /// `GoodbyeReason::AudioDeviceError`.
    const DEVICE_FAILED: u32 = 1;
    let mut call = ScriptedCall::connected().await;
    call.use_input_device(STALE_INPUT_DEVICE_ID).await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.prompts.accept();
    let device_failed = ScriptedControl::Goodbye {
        reason: DEVICE_FAILED,
    };
    assert_eq!(read_scripted_control(&mut call.recv).await, device_failed);
    call.hears_one_end().await;

    call.send(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;

    call.assert_silent().await;
    assert_eq!(call.ends_heard(), 1);
    assert_eq!(call.slot(), CallSlotState::Idle);
    call.use_input_device(MOCK_DEVICE_ID).await;
    call.send(ScriptedControl::hello(OFFER + 1)).await;
    call.prompts.wait_opened_count(2).await;
    call.shut_down().await;
}
