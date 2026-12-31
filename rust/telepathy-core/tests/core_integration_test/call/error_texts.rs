//! The texts of errors and of a call's end.
use telepathy_core::engine::error::{
    CALL_END_ALREADY_ACTIVE, CALL_END_AUDIO_DEVICE_FAILURE, CALL_END_FRONTEND_UNRESPONSIVE,
    CALL_END_GENERIC, CALL_END_SESSION_STOPPED, CALL_END_TIMEOUT, CallEndMessage, Error, ErrorKind,
    GoodbyeReason, peer_busy_message, peer_goodbye_reason_message, peer_no_response_message,
    peer_not_accepted_message, peer_unexpected_message,
};

#[test]
fn from_text_passes_through_user_facing_copy() {
    let message = CallEndMessage::from_text("custom copy");
    assert_eq!(message.into_string(), "custom copy");
}

#[test]
fn from_error_maps_session_stopped() {
    let error: Error = ErrorKind::SessionStopped.into();
    assert_eq!(
        CallEndMessage::from_error(&error).into_string(),
        CALL_END_SESSION_STOPPED
    );
}

#[test]
fn from_error_maps_an_unresponsive_frontend() {
    let error: Error = ErrorKind::FrontendUnresponsive.into();
    assert_eq!(
        CallEndMessage::from_error(&error).into_string(),
        CALL_END_FRONTEND_UNRESPONSIVE
    );
}

/// It names no device, because none was asked.
#[test]
fn a_device_thread_that_did_not_start_ends_the_call_as_an_audio_failure() {
    let error: Error = ErrorKind::AudioThreadNotStarted.into();
    let message = CallEndMessage::from_error(&error).into_string();
    assert_eq!(message, "Audio could not be started");
    assert_eq!(error.to_string(), message);
    assert_eq!(GoodbyeReason::from(&error), GoodbyeReason::AudioDeviceError);
}

#[test]
fn an_error_prints_what_went_wrong() {
    let cases = [
        (ErrorKind::SessionStopped, "Session stopped"),
        (ErrorKind::NoActiveCall, "No active call with this contact"),
        (
            ErrorKind::AudioInputStream("xrun".to_string()),
            "Input stream error: xrun",
        ),
        (ErrorKind::TransportSend, "Transport failed on send"),
        (ErrorKind::InvalidEncoder, "Invalid encoder"),
        (ErrorKind::PlatformUnavailable, "Video platform unavailable"),
        (
            ErrorKind::SessionDirectoryStopped,
            "Session directory stopped unexpectedly",
        ),
        (ErrorKind::AttachmentsTooLarge, "Attachments too large"),
        (
            ErrorKind::FrontendUnresponsive,
            "The frontend stopped answering call observations",
        ),
    ];
    for (kind, text) in cases {
        assert_eq!(Error::from(kind).to_string(), text);
    }
}

#[test]
fn from_error_maps_call_already_active() {
    let error: Error = ErrorKind::CallAlreadyActive.into();
    assert_eq!(
        CallEndMessage::from_error(&error).into_string(),
        CALL_END_ALREADY_ACTIVE
    );
}

#[test]
fn from_error_maps_audio_error_kinds() {
    for kind in [
        ErrorKind::AudioInputStream("anything".to_string()),
        ErrorKind::AudioOutputStream("anything".to_string()),
    ] {
        let error: Error = kind.into();
        assert_eq!(
            CallEndMessage::from_error(&error).into_string(),
            CALL_END_AUDIO_DEVICE_FAILURE
        );
    }
}

#[tokio::test]
async fn from_error_maps_timeout_to_user_facing_copy() {
    // `Elapsed` cannot be constructed directly.
    let error: Error = match tokio::time::timeout(
        std::time::Duration::from_millis(1),
        std::future::pending::<()>(),
    )
    .await
    {
        Ok(_) => unreachable!("future is pending"),
        Err(elapsed) => elapsed.into(),
    };
    assert_eq!(error.to_string(), "The connection timed out");
    assert_eq!(
        CallEndMessage::from_error(&error).into_string(),
        CALL_END_TIMEOUT
    );
}

#[test]
fn from_error_maps_other_kinds_to_generic_copy() {
    for kind in [
        ErrorKind::Poison("test poison"),
        ErrorKind::TransportSend,
        ErrorKind::TransportRecv,
    ] {
        let error: Error = kind.into();
        assert_eq!(
            CallEndMessage::from_error(&error).into_string(),
            CALL_END_GENERIC,
            "internal wording for {error:?} leaked to CallEnded"
        );
        // The internal wording differs from the generic copy, or the check above
        // proves nothing.
        assert_ne!(error.to_string(), CALL_END_GENERIC);
    }
}

#[test]
fn from_goodbye_reason_converts_to_user_facing_copy() {
    assert_eq!(
        CallEndMessage::from_goodbye_reason(GoodbyeReason::SessionStopped).into_string(),
        CALL_END_SESSION_STOPPED
    );
    assert_eq!(
        CallEndMessage::from_goodbye_reason(GoodbyeReason::AudioDeviceError).into_string(),
        CALL_END_AUDIO_DEVICE_FAILURE
    );
    assert_eq!(
        CallEndMessage::from_goodbye_reason(GoodbyeReason::Error).into_string(),
        CALL_END_GENERIC
    );
    assert_eq!(
        CallEndMessage::from_goodbye_reason(GoodbyeReason::None).into_string(),
        "",
        "normal hangup must not surface as a failure message"
    );
    assert!(
        CallEndMessage::from_goodbye_reason(GoodbyeReason::None)
            .into_string()
            .is_empty(),
        "normal hangup must produce an explicitly silent CallEnded message"
    );
}

#[test]
fn peer_message_helpers_format_user_facing_copy() {
    assert_eq!(peer_busy_message("Alice"), "Alice is busy");
    assert_eq!(
        peer_no_response_message("Alice"),
        "Alice did not respond to the call"
    );
    assert_eq!(
        peer_not_accepted_message("Alice"),
        "Alice did not accept the call"
    );
    assert_eq!(
        peer_goodbye_reason_message("Alice", GoodbyeReason::SessionStopped),
        "Alice did not accept the call because the session was stopped"
    );
    assert_eq!(
        peer_goodbye_reason_message("Alice", GoodbyeReason::AudioDeviceError),
        "Alice did not accept the call because of an audio device problem"
    );
    assert_eq!(
        peer_goodbye_reason_message("Alice", GoodbyeReason::Error),
        "Alice did not accept the call because of an unexpected problem"
    );
    assert_eq!(
        peer_goodbye_reason_message("Alice", GoodbyeReason::None),
        "Alice did not accept the call"
    );
    assert_eq!(
        peer_unexpected_message("Alice"),
        "Received an unexpected message from Alice"
    );
}
