//! What the user reads when a call ends or never starts.

use super::{AudioStreamDirection, AudioStreamError, Error, ErrorKind, GoodbyeReason};

pub const CALL_END_ALREADY_ACTIVE: &str = "A call is already active";
pub const CALL_END_AUDIO_DEVICE_FAILURE: &str = "Audio device error";
pub const CALL_END_AUDIO_INPUT_FAILURE: &str = "Microphone error";
pub const CALL_END_AUDIO_OUTPUT_FAILURE: &str = "Speaker error";
pub const CALL_END_MICROPHONE_UNRESPONSIVE: &str = "The microphone did not respond";
pub const CALL_END_SPEAKER_UNRESPONSIVE: &str = "The speaker did not respond";
pub const CALL_END_AUDIO_NOT_STARTED: &str = "Audio could not be started";
pub const CALL_END_GENERIC: &str = "The call ended unexpectedly";
pub const CALL_END_SESSION_STOPPED: &str = "The session was stopped";
pub const CALL_END_TIMEOUT: &str = "The connection timed out";
pub const CALL_END_FRONTEND_UNRESPONSIVE: &str = "The app stopped responding";
pub const CALL_END_PEER_FRONTEND_UNRESPONSIVE: &str = "The other app stopped responding";

#[cfg(target_family = "wasm")]
pub const MICROPHONE_REFUSED: &str = "Telepathy needs the microphone for calls. \
     Allow it in the browser's site settings and try again.";

/// User-visible copy for `CallState::CallEnded`. Every emission goes through this type,
/// so that internal error wording and wire reasons never reach the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallEndMessage {
    text: String,
}

impl CallEndMessage {
    pub fn from_text(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }

    pub fn from_error(error: &Error) -> Self {
        let text = match &error.kind {
            ErrorKind::SessionStopped => CALL_END_SESSION_STOPPED.to_string(),
            ErrorKind::CallAlreadyActive => CALL_END_ALREADY_ACTIVE.to_string(),
            ErrorKind::AudioError(_)
            | ErrorKind::AudioInputStream(_)
            | ErrorKind::AudioOutputStream(_)
            | ErrorKind::DeviceError(_) => CALL_END_AUDIO_DEVICE_FAILURE.to_string(),
            ErrorKind::MicrophoneUnresponsive => CALL_END_MICROPHONE_UNRESPONSIVE.to_string(),
            ErrorKind::SpeakerUnresponsive => CALL_END_SPEAKER_UNRESPONSIVE.to_string(),
            ErrorKind::AudioThreadNotStarted => CALL_END_AUDIO_NOT_STARTED.to_string(),
            #[cfg(target_family = "wasm")]
            ErrorKind::MicrophoneRefused => MICROPHONE_REFUSED.to_string(),
            ErrorKind::Timeout(_) => CALL_END_TIMEOUT.to_string(),
            #[cfg(target_family = "wasm")]
            ErrorKind::WasmTimeout(_) => CALL_END_TIMEOUT.to_string(),
            ErrorKind::FrontendUnresponsive => CALL_END_FRONTEND_UNRESPONSIVE.to_string(),
            _ => CALL_END_GENERIC.to_string(),
        };
        Self { text }
    }

    pub fn from_stream_error(error: &AudioStreamError) -> Self {
        let text = match error.direction {
            AudioStreamDirection::Input => CALL_END_AUDIO_INPUT_FAILURE.to_string(),
            AudioStreamDirection::Output => CALL_END_AUDIO_OUTPUT_FAILURE.to_string(),
        };
        Self { text }
    }

    /// `GoodbyeReason::None` becomes an empty string, for which the frontend shows no
    /// failure dialog.
    pub fn from_goodbye_reason(reason: GoodbyeReason) -> Self {
        let text = match reason {
            GoodbyeReason::None => String::new(),
            GoodbyeReason::SessionStopped | GoodbyeReason::SessionReplaced => {
                CALL_END_SESSION_STOPPED.to_string()
            }
            GoodbyeReason::AudioDeviceError => CALL_END_AUDIO_DEVICE_FAILURE.to_string(),
            GoodbyeReason::Error => CALL_END_GENERIC.to_string(),
            GoodbyeReason::FrontendUnresponsive => CALL_END_PEER_FRONTEND_UNRESPONSIVE.to_string(),
        };
        Self { text }
    }

    pub fn into_string(self) -> String {
        self.text
    }
}

pub fn peer_busy_message(nickname: &str) -> String {
    format!("{nickname} is busy")
}

pub fn peer_no_response_message(nickname: &str) -> String {
    format!("{nickname} did not respond to the call")
}

pub fn peer_not_accepted_message(nickname: &str) -> String {
    format!("{nickname} did not accept the call")
}

pub fn peer_goodbye_reason_message(nickname: &str, reason: GoodbyeReason) -> String {
    match reason {
        GoodbyeReason::SessionStopped | GoodbyeReason::SessionReplaced => {
            format!("{nickname} did not accept the call because the session was stopped")
        }
        GoodbyeReason::AudioDeviceError => {
            format!("{nickname} did not accept the call because of an audio device problem")
        }
        GoodbyeReason::Error => {
            format!("{nickname} did not accept the call because of an unexpected problem")
        }
        GoodbyeReason::FrontendUnresponsive => {
            format!("{nickname} did not accept the call because their app stopped responding")
        }
        GoodbyeReason::None => format!("{nickname} did not accept the call"),
    }
}

pub fn peer_unexpected_message(nickname: &str) -> String {
    format!("Received an unexpected message from {nickname}")
}
