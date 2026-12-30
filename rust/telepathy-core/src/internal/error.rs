pub use crate::internal::messages::GoodbyeReason;
use crate::internal::room::MAX_ROOM_MEMBERS;
#[cfg(target_family = "wasm")]
use flutter_rust_bridge::for_generated::futures::channel::oneshot::Canceled;
use iroh::PublicKey;
#[cfg(not(target_family = "wasm"))]
use iroh::endpoint::InvalidSocketAddr;
use iroh::endpoint::{BindError, ConnectionError};
use std::fmt::{Display, Formatter};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use telepathy_audio::devices::DeviceError;
use tokio::task::JoinError;
use tokio::time::error::Elapsed;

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

#[derive(Debug)]
pub struct Error {
    pub(crate) kind: ErrorKind,
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Self {
            kind: ErrorKind::Io(err),
        }
    }
}

impl From<speedy::Error> for Error {
    fn from(err: speedy::Error) -> Self {
        Self {
            kind: ErrorKind::MessageCodec(err),
        }
    }
}

impl From<JoinError> for Error {
    fn from(err: JoinError) -> Self {
        Self {
            kind: ErrorKind::Join(err),
        }
    }
}

impl From<Elapsed> for Error {
    fn from(err: Elapsed) -> Self {
        Self {
            kind: ErrorKind::Timeout(err),
        }
    }
}

#[cfg(target_family = "wasm")]
impl From<Canceled> for Error {
    fn from(err: Canceled) -> Self {
        Self {
            kind: ErrorKind::Canceled(err),
        }
    }
}

#[cfg(target_family = "wasm")]
impl From<wasmtimer::tokio::error::Elapsed> for Error {
    fn from(err: wasmtimer::tokio::error::Elapsed) -> Self {
        Self {
            kind: ErrorKind::WasmTimeout(err),
        }
    }
}

impl From<telepathy_audio::Error> for Error {
    fn from(err: telepathy_audio::Error) -> Self {
        #[cfg(target_family = "wasm")]
        if matches!(
            err,
            telepathy_audio::Error::Wasm(telepathy_audio::WasmError::MicrophoneRefused)
        ) {
            return ErrorKind::MicrophoneRefused.into();
        }
        Self {
            kind: ErrorKind::AudioError(err),
        }
    }
}

impl From<DeviceError> for Error {
    fn from(err: DeviceError) -> Self {
        Self {
            kind: ErrorKind::DeviceError(err),
        }
    }
}

impl From<BindError> for Error {
    fn from(err: BindError) -> Self {
        Self {
            kind: ErrorKind::BindError(err),
        }
    }
}

impl From<ConnectionError> for Error {
    fn from(err: ConnectionError) -> Self {
        Self {
            kind: ErrorKind::Connection(err),
        }
    }
}

#[cfg(not(target_family = "wasm"))]
impl From<InvalidSocketAddr> for Error {
    fn from(err: InvalidSocketAddr) -> Self {
        Self {
            kind: ErrorKind::InvalidSocketAddr(err),
        }
    }
}

impl From<ErrorKind> for Error {
    fn from(kind: ErrorKind) -> Self {
        Self { kind }
    }
}

impl Display for Error {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}",
            match self.kind {
                ErrorKind::Io(ref err) => format!("IO error: {}", err),
                ErrorKind::MessageCodec(ref err) => format!("Message codec error: {}", err),
                ErrorKind::Join(ref err) => format!("Join error: {}", err),
                ErrorKind::Timeout(_) => "The connection timed out".to_string(),
                #[cfg(target_family = "wasm")]
                ErrorKind::WasmTimeout(_) => "The connection timed out".to_string(),
                ErrorKind::AudioError(ref err) => format!("Audio error: {err}"),
                #[cfg(target_family = "wasm")]
                ErrorKind::MicrophoneRefused => MICROPHONE_REFUSED.to_string(),
                ErrorKind::AudioInputStream(ref err) => format!("Input stream error: {err}"),
                ErrorKind::AudioOutputStream(ref err) => format!("Output stream error: {err}"),
                ErrorKind::MicrophoneUnresponsive => CALL_END_MICROPHONE_UNRESPONSIVE.to_string(),
                ErrorKind::SpeakerUnresponsive => CALL_END_SPEAKER_UNRESPONSIVE.to_string(),
                ErrorKind::AudioThreadNotStarted => CALL_END_AUDIO_NOT_STARTED.to_string(),
                #[cfg(target_family = "wasm")]
                ErrorKind::Canceled(ref err) => format!("Canceled: {}", err),
                ErrorKind::DeviceError(ref err) => format!("Device error: {}", err),
                ErrorKind::BindError(ref err) => format!("Bind error: {}", err),
                ErrorKind::Connection(ref err) => format!("Connection error: {}", err),
                ErrorKind::Poison(msg) => format!("Poison error: {}", msg),
                #[cfg(not(target_family = "wasm"))]
                ErrorKind::InvalidSocketAddr(ref err) => format!("Invalid socket address: {}", err),
                ErrorKind::InvalidContactFormat => "Invalid contact format".to_string(),
                ErrorKind::TransportSend => "Transport failed on send".to_string(),
                ErrorKind::TransportRecv => "Transport failed on receive".to_string(),
                #[cfg(not(target_family = "wasm"))]
                ErrorKind::InvalidEncoder => "Invalid encoder".to_string(),
                ErrorKind::PlatformUnavailable => "Video platform unavailable".to_string(),
                ErrorKind::NoIdentityAvailable => "No identity available".to_string(),
                ErrorKind::CallAlreadyActive => "A call is already active".to_string(),
                ErrorKind::NoActiveCall => "No active call with this contact".to_string(),
                ErrorKind::SessionStopped => "Session stopped".to_string(),
                ErrorKind::NoSessionForContact => "No session found for contact".to_string(),
                ErrorKind::ManagerRestartDuringCall =>
                    "Cannot restart manager while a call is active".to_string(),
                ErrorKind::RuntimeNotReady =>
                    "Runtime configuration has not been applied by the session manager".to_string(),
                ErrorKind::RuntimeSuperseded =>
                    "Runtime configuration was superseded before the session manager applied it"
                        .to_string(),
                ErrorKind::RuntimeSetupFailed =>
                    "Session manager setup failed before the runtime configuration was applied"
                        .to_string(),
                ErrorKind::RelayUnreachable(ref failure) =>
                    format!("Could not connect to a relay in time: {failure}"),
                ErrorKind::RuntimeManagerStopped =>
                    "Session manager stopped before the runtime configuration was applied"
                        .to_string(),
                ErrorKind::SessionDirectoryStopped =>
                    "Session directory stopped unexpectedly".to_string(),
                ErrorKind::AttachmentsTooLarge => "Attachments too large".to_string(),
                ErrorKind::ChatOverLimits =>
                    "The message or an attachment name is too long, or it has too many attachments"
                        .to_string(),
                ErrorKind::RoomTooLarge =>
                    format!("A room can have at most {MAX_ROOM_MEMBERS} members"),
                ErrorKind::PeerBlocked(peer) => format!("You blocked the peer {peer}"),
                ErrorKind::RingtoneTooLarge => "Encoded ringtone is too large".to_string(),
                ErrorKind::RingtoneTooLong =>
                    "This ringtone is too long. Choose a shorter sound file.".to_string(),
                ErrorKind::InvalidModel => "Invalid RNN model".to_string(),
                ErrorKind::FrontendUnresponsive =>
                    "The frontend stopped answering call observations".to_string(),
            }
        )
    }
}

impl Error {
    pub(crate) fn is_session_critical(&self) -> bool {
        matches!(
            self.kind,
            ErrorKind::TransportRecv | ErrorKind::TransportSend
        )
    }

    pub(crate) fn is_session_stopped(&self) -> bool {
        matches!(self.kind, ErrorKind::SessionStopped)
    }

    pub(crate) fn is_audio_error(&self) -> bool {
        match self.kind {
            ErrorKind::AudioError(_)
            | ErrorKind::AudioInputStream(_)
            | ErrorKind::AudioOutputStream(_)
            | ErrorKind::MicrophoneUnresponsive
            | ErrorKind::SpeakerUnresponsive
            | ErrorKind::AudioThreadNotStarted
            | ErrorKind::DeviceError(_) => true,
            #[cfg(target_family = "wasm")]
            ErrorKind::MicrophoneRefused => true,
            _ => false,
        }
    }
}

#[derive(Debug)]
pub enum ErrorKind {
    Io(std::io::Error),
    MessageCodec(speedy::Error),
    Join(JoinError),
    Timeout(Elapsed),
    #[cfg(target_family = "wasm")]
    WasmTimeout(wasmtimer::tokio::error::Elapsed),
    AudioError(telepathy_audio::Error),
    /// The browser asked for the microphone and was refused.
    #[cfg(target_family = "wasm")]
    MicrophoneRefused,
    AudioInputStream(String),
    AudioOutputStream(String),
    /// The driver did not open the microphone in time.
    MicrophoneUnresponsive,
    /// The driver did not open the speaker in time.
    SpeakerUnresponsive,
    /// The system started no thread for the calls into the audio driver.
    AudioThreadNotStarted,
    #[cfg(target_family = "wasm")]
    Canceled(Canceled),
    DeviceError(DeviceError),
    BindError(BindError),
    Connection(ConnectionError),
    #[cfg(not(target_family = "wasm"))]
    InvalidSocketAddr(InvalidSocketAddr),
    Poison(&'static str),
    InvalidContactFormat,
    TransportSend,
    TransportRecv,
    #[cfg(not(target_family = "wasm"))]
    InvalidEncoder,
    PlatformUnavailable,
    NoIdentityAvailable,
    CallAlreadyActive,
    /// Chat was sent to a contact without an active direct call.
    NoActiveCall,
    SessionStopped,
    NoSessionForContact,
    ManagerRestartDuringCall,
    RuntimeNotReady,
    RuntimeSuperseded,
    RuntimeSetupFailed,
    /// Why the last attempt to connect to a relay failed.
    RelayUnreachable(String),
    RuntimeManagerStopped,
    SessionDirectoryStopped,
    AttachmentsTooLarge,
    /// A chat message has too much text, too many attachments or too long an
    /// attachment name.
    ChatOverLimits,
    /// A room was joined with more members than a room can have.
    RoomTooLarge,
    /// A session or a room was started with a peer the user blocked.
    PeerBlocked(PublicKey),
    RingtoneTooLarge,
    /// The player refuses a ringtone with this much sound.
    RingtoneTooLong,
    InvalidModel,
    /// The frontend fell too far behind on a call's observations (unanswered
    /// chat deliveries), so the call was ended.
    FrontendUnresponsive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AudioStreamDirection {
    Input,
    Output,
}

#[derive(Debug, Clone)]
pub struct AudioStreamError {
    direction: AudioStreamDirection,
    message: String,
    /// Set once the stream this error came from is no longer in use.
    retired: Arc<AtomicBool>,
}

impl AudioStreamError {
    pub(crate) fn new(
        direction: AudioStreamDirection,
        message: String,
        retired: Arc<AtomicBool>,
    ) -> Self {
        Self {
            direction,
            message,
            retired,
        }
    }

    /// Whether the call or room gave up the stream after it reported this error.
    pub(crate) fn is_retired(&self) -> bool {
        self.retired.load(Relaxed)
    }

    pub(crate) fn remote_reason(&self) -> GoodbyeReason {
        GoodbyeReason::AudioDeviceError
    }

    pub(crate) fn into_error_kind(self) -> ErrorKind {
        match self.direction {
            AudioStreamDirection::Input => ErrorKind::AudioInputStream(self.message),
            AudioStreamDirection::Output => ErrorKind::AudioOutputStream(self.message),
        }
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
