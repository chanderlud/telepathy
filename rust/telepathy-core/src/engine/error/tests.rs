use super::{
    AudioStreamDirection, AudioStreamError, CALL_END_AUDIO_INPUT_FAILURE,
    CALL_END_AUDIO_OUTPUT_FAILURE, CallEndMessage, Error, ErrorKind, GoodbyeReason,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// What the session loop, the goodbye reason and the end of a call decide on.
#[test]
fn an_error_is_classified_by_its_kind() {
    let stream_error = |direction| {
        AudioStreamError::new(direction, "xrun".to_string(), Arc::default()).into_error_kind()
    };
    // (kind, ends the session, a stopped session, an audio failure)
    let cases = [
        (ErrorKind::TransportSend, true, false, false),
        (ErrorKind::TransportRecv, true, false, false),
        (ErrorKind::SessionStopped, false, true, false),
        (
            stream_error(AudioStreamDirection::Input),
            false,
            false,
            true,
        ),
        (
            stream_error(AudioStreamDirection::Output),
            false,
            false,
            true,
        ),
        (ErrorKind::FrontendUnresponsive, false, false, false),
        (ErrorKind::NoActiveCall, false, false, false),
    ];
    for (kind, critical, stopped, audio) in cases {
        let error: Error = kind.into();
        assert_eq!(error.is_session_critical(), critical, "{error:?}");
        assert_eq!(error.is_session_stopped(), stopped, "{error:?}");
        assert_eq!(error.is_audio_error(), audio, "{error:?}");
    }
}

/// The endpoint's reason for refusing a listen address stays in the message.
#[test]
fn a_refused_listen_address_prints_the_endpoints_reason() {
    let refused = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
        .bind_addr("no address")
        .expect_err("the endpoint refuses what is no socket address");
    let reason = refused.to_string();

    let error = Error::from(refused);

    assert!(matches!(error.kind, ErrorKind::InvalidSocketAddr(_)));
    assert_eq!(
        error.to_string(),
        format!("Invalid socket address: {reason}")
    );
}

#[test]
fn a_stream_error_is_retired_with_its_stream() {
    let retired = Arc::new(AtomicBool::new(false));
    let error = AudioStreamError::new(
        AudioStreamDirection::Output,
        "device unplugged".to_string(),
        Arc::clone(&retired),
    );
    assert!(!error.is_retired());
    retired.store(true, Relaxed);
    assert!(error.is_retired());
}

#[test]
fn from_stream_error_distinguishes_input_and_output_directions() {
    let input_error = AudioStreamError::new(
        AudioStreamDirection::Input,
        "cpal driver reset".to_string(),
        Arc::default(),
    );
    assert_eq!(
        CallEndMessage::from_stream_error(&input_error).into_string(),
        CALL_END_AUDIO_INPUT_FAILURE,
        "input stream errors must surface as the microphone copy"
    );

    let output_error = AudioStreamError::new(
        AudioStreamDirection::Output,
        "device unplugged".to_string(),
        Arc::default(),
    );
    assert_eq!(
        CallEndMessage::from_stream_error(&output_error).into_string(),
        CALL_END_AUDIO_OUTPUT_FAILURE,
        "output stream errors must surface as the speaker copy"
    );

    assert_eq!(input_error.remote_reason(), GoodbyeReason::AudioDeviceError);
    assert_eq!(
        output_error.remote_reason(),
        GoodbyeReason::AudioDeviceError
    );

    assert!(
        !CallEndMessage::from_stream_error(&input_error)
            .into_string()
            .contains("cpal driver reset"),
        "raw cpal wording leaked through input CallEndMessage"
    );
    assert!(
        !CallEndMessage::from_stream_error(&output_error)
            .into_string()
            .contains("device unplugged"),
        "raw driver wording leaked through output CallEndMessage"
    );
}
