mod audio_stream;
mod call_end;

pub use crate::engine::session::messages::GoodbyeReason;
pub(crate) use audio_stream::AudioStreamDirection;
pub use audio_stream::AudioStreamError;
#[cfg(target_family = "wasm")]
pub use call_end::MICROPHONE_REFUSED;
pub use call_end::{
    CALL_END_ALREADY_ACTIVE, CALL_END_AUDIO_DEVICE_FAILURE, CALL_END_AUDIO_INPUT_FAILURE,
    CALL_END_AUDIO_NOT_STARTED, CALL_END_AUDIO_OUTPUT_FAILURE, CALL_END_FRONTEND_UNRESPONSIVE,
    CALL_END_GENERIC, CALL_END_MICROPHONE_UNRESPONSIVE, CALL_END_PEER_FRONTEND_UNRESPONSIVE,
    CALL_END_SESSION_STOPPED, CALL_END_SPEAKER_UNRESPONSIVE, CALL_END_TIMEOUT, CallEndMessage,
    peer_busy_message, peer_goodbye_reason_message, peer_no_response_message,
    peer_not_accepted_message, peer_unexpected_message,
};

use crate::engine::room::MAX_ROOM_MEMBERS;
#[cfg(target_family = "wasm")]
use flutter_rust_bridge::for_generated::futures::channel::oneshot::Canceled;
use iroh::PublicKey;
#[cfg(not(target_family = "wasm"))]
use iroh::endpoint::InvalidSocketAddr;
use iroh::endpoint::{BindError, ConnectionError};
use std::fmt::{Display, Formatter};
use telepathy_audio::devices::DeviceError;
use tokio::task::JoinError;
use tokio::time::error::Elapsed;

#[derive(Debug)]
pub struct Error {
    pub(crate) kind: ErrorKind,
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

#[cfg(test)]
mod tests;
