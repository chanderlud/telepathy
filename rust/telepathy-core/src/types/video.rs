use serde::Serialize;
use speedy::{Readable, Writable};
use uuid::Uuid;

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct VideoSessionId(pub [u8; 16]);

impl VideoSessionId {
    pub(crate) fn new() -> Self {
        Self(Uuid::new_v4().into_bytes())
    }
}

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VideoSource {
    Display,
}

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VideoRole {
    Sender,
    Receiver,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VideoPhase {
    /// A local offer is waiting for the peer.
    Offering,
    /// Both sides agreed and media is starting.
    Starting,
    /// Media is flowing.
    Active,
    /// The session ended and its resources were released.
    Terminal,
}

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VideoTerminalReason {
    Stopped,
    Rejected,
    Failed,
    TransportEnded,
    Teardown,
}

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VideoCodec {
    H264,
    Hevc,
    Av1,
}

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VideoMediaFormat {
    MpegTs(VideoCodec),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VideoUnavailable {
    PlatformUnsupported,
    RuntimeUnavailable,
    SourceUnavailable(VideoSource),
    FormatUnavailable(VideoMediaFormat),
    ConfigurationUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VideoSessionIdentity {
    pub peer_id: String,
    pub session_id: VideoSessionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum VideoStartOutcome {
    Requested(VideoSessionIdentity),
    Unavailable(VideoUnavailable),
    NoSession,
    AlreadyActive,
    Failed(VideoTerminalReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VideoStopOutcome {
    Stopped,
    NotFound,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VideoLifecycleEvent {
    pub identity: VideoSessionIdentity,
    pub role: VideoRole,
    pub source: VideoSource,
    pub phase: VideoPhase,
    pub terminal_reason: Option<VideoTerminalReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VideoCapabilityAvailability {
    Available,
    Unavailable(VideoUnavailable),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VideoSourceCapability {
    pub source: VideoSource,
    pub formats: Vec<VideoMediaFormat>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VideoCapabilities {
    pub send: VideoCapabilityAvailability,
    pub receive: VideoCapabilityAvailability,
    pub send_sources: Vec<VideoSourceCapability>,
    pub receive_formats: Vec<VideoMediaFormat>,
}

impl VideoCapabilities {
    pub(crate) fn formats(
        &self,
        source: VideoSource,
    ) -> std::result::Result<&[VideoMediaFormat], VideoUnavailable> {
        if let VideoCapabilityAvailability::Unavailable(reason) = self.send {
            return Err(reason);
        }
        self.send_sources
            .iter()
            .find(|capability| capability.source == source)
            .map(|capability| capability.formats.as_slice())
            .ok_or(VideoUnavailable::SourceUnavailable(source))
    }
}
