pub(crate) mod call;
mod control;
mod descriptor;
pub(crate) mod platform;
mod preamble;
mod sessions;
pub(crate) mod transport;

pub(crate) use crate::types::{
    VideoCodec, VideoLifecycleEvent, VideoMediaFormat, VideoPhase, VideoRole, VideoSessionId,
    VideoSessionIdentity, VideoSource, VideoTerminalReason,
};
pub(crate) use control::{VideoControl, VideoEnvelope, VideoMessage, VideoRejectReason};
pub(crate) use descriptor::{MAX_VIDEO_DIMENSION, VideoMediaDescriptor};
pub(crate) use preamble::{
    VIDEO_PREAMBLE_MAX_LENGTH, VideoPreamble, VideoProtocolError, decode_preamble, encode_preamble,
};
pub(crate) use sessions::{OfferAdmission, VideoLaunch, VideoSessions, VideoWorkerStartup};
use std::time::Duration;

/// Revision of the video control body and the media preamble. A peer that cannot read a
/// revision rejects or ends only that video session.
pub(crate) const VIDEO_PROTOCOL_REVISION: u8 = 1;

/// The single startup budget for a session, from offer to first media.
pub(crate) const VIDEO_NEGOTIATION_TIMEOUT: Duration = Duration::from_secs(15);
