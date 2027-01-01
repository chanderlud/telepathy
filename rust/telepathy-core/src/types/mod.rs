// Import the types from here. The modules are visible to the crate because the generated
// bindings name each type by its module.
pub(crate) mod chat;
pub(crate) mod codec;
pub(crate) mod contact;
pub(crate) mod error;
pub(crate) mod event;
pub(crate) mod network;
pub(crate) mod screenshare;
pub(crate) mod video;

pub use chat::{ChatFile, ChatMessage, ReceivedChat};
pub use codec::CodecConfig;
pub use contact::Contact;
pub use error::DartError;
pub use event::{
    CallState, CoreEvent, IncomingCall, ManagerState, MemberStatistics, SessionStatus, Statistics,
};
pub use iroh::{PublicKey, SecretKey};
#[cfg(not(target_family = "wasm"))]
pub(crate) use network::check_server_url;
pub use network::{
    AppliedNetworkSettings, NetworkConfig, NetworkSettings, NetworkSettingsError,
    NetworkSettingsField, is_allowed_server_url,
};
pub(crate) use network::{NetworkValues, ParsedNetworkSettings};
#[cfg(test)]
pub(crate) use screenshare::ScreenshareConfigDisk;
pub use screenshare::{Capabilities, RecordingConfig, ScreenshareConfig};
pub use video::{
    VideoCapabilities, VideoCapabilityAvailability, VideoCodec, VideoLifecycleEvent,
    VideoMediaFormat, VideoPhase, VideoRole, VideoSessionId, VideoSessionIdentity, VideoSource,
    VideoSourceCapability, VideoStartOutcome, VideoStopOutcome, VideoTerminalReason,
    VideoUnavailable,
};

/// The error message returned when a caller supplies a non-32-byte identity key.
/// Shared by the Flutter binding and the CLI so the user-facing wording stays in sync.
pub const IDENTITY_KEY_LENGTH_MESSAGE: &str = "Key must be 32 bytes";

#[cfg(test)]
mod tests;
