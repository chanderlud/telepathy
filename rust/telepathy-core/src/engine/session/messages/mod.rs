mod room;

pub(crate) use room::{RoomControl, RoomJoinAdmission, RoomMessage};

use crate::engine::error::{Error, ErrorKind};
use crate::engine::video::{VideoControl, VideoEnvelope};
use serde::Serialize;
use speedy::{Readable, Writable};
use std::fmt;

#[derive(Readable, Writable, Clone)]
pub(crate) enum ProtocolMessage {
    Hello {
        ringtone: Option<Vec<u8>>,
        audio_header: AudioHeader,
        room_hash: Option<u64>,
        /// Identifies the call offer; a call re-driven on a collision replacement keeps
        /// it, so the callee can apply an answer it already gave to the same offer.
        offer_id: u64,
    },
    /// Accepts the offer `offer_id`. Every answer names its offer, so a caller can
    /// ignore one that arrives after it moved on to a newer offer.
    HelloAck {
        audio_header: AudioHeader,
        offer_id: u64,
    },
    /// Declines the offer `offer_id`, or reports that its prompt expired.
    Reject {
        offer_id: u64,
        reason: RejectReason,
    },
    /// The callee is in another call and cannot take the offer `offer_id`.
    Busy {
        offer_id: u64,
    },
    Goodbye {
        reason: GoodbyeReason,
    },
    Chat {
        text: String,
        attachments: Vec<Attachment>,
    },
    KeepAlive,
    /// Video controls travel in a fixed envelope so a peer can scope a body it cannot read
    /// to one video session instead of failing the whole call.
    Video {
        envelope: VideoEnvelope,
    },
    /// The caller gave up on the offer before it was answered. The callee closes its
    /// prompt, on whichever session holds it.
    Withdraw {
        offer_id: u64,
    },
    /// A direct caller's preferences. Datagrams can overtake this message, so each
    /// frame also carries its own encoding.
    AudioConfig {
        codec_enabled: bool,
        vbr: bool,
        residual_bits: f64,
    },
}

impl ProtocolMessage {
    pub(crate) fn error_goodbye(error: &Error) -> Self {
        Self::Goodbye {
            reason: GoodbyeReason::from(error),
        }
    }

    pub(crate) fn goodbye() -> Self {
        Self::Goodbye {
            reason: GoodbyeReason::None,
        }
    }

    /// The offer this message answers, for `HelloAck`, `Reject` and `Busy`.
    pub(crate) fn answered_offer(&self) -> Option<u64> {
        match self {
            Self::HelloAck { offer_id, .. }
            | Self::Reject { offer_id, .. }
            | Self::Busy { offer_id } => Some(*offer_id),
            _ => None,
        }
    }

    pub(crate) fn video(control: VideoControl) -> Self {
        Self::Video {
            envelope: VideoEnvelope::seal(control),
        }
    }
}

/// Prints sizes instead of what a peer fills with content, so that a logged message
/// neither keeps that content nor grows with it.
impl fmt::Debug for ProtocolMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Naming every variant and field makes a new one a decision here.
        match self {
            Self::Hello {
                ringtone,
                audio_header,
                room_hash,
                offer_id,
            } => f
                .debug_struct("Hello")
                .field("ringtone_bytes", &ringtone.as_ref().map(Vec::len))
                .field("audio_header", audio_header)
                .field("room_hash", room_hash)
                .field("offer_id", offer_id)
                .finish(),
            Self::HelloAck {
                audio_header,
                offer_id,
            } => f
                .debug_struct("HelloAck")
                .field("audio_header", audio_header)
                .field("offer_id", offer_id)
                .finish(),
            Self::Reject { offer_id, reason } => f
                .debug_struct("Reject")
                .field("offer_id", offer_id)
                .field("reason", reason)
                .finish(),
            Self::Busy { offer_id } => f.debug_struct("Busy").field("offer_id", offer_id).finish(),
            Self::Goodbye { reason } => f.debug_struct("Goodbye").field("reason", reason).finish(),
            // One frame can hold hundreds of thousands of attachments, so print
            // how many there are instead of each one.
            Self::Chat { text, attachments } => f
                .debug_struct("Chat")
                .field("text_bytes", &text.len())
                .field("attachments", &attachments.len())
                .finish(),
            Self::KeepAlive => f.write_str("KeepAlive"),
            Self::Video { envelope } => {
                f.debug_struct("Video").field("envelope", envelope).finish()
            }
            Self::AudioConfig {
                codec_enabled,
                vbr,
                residual_bits,
            } => f
                .debug_struct("AudioConfig")
                .field("codec_enabled", codec_enabled)
                .field("vbr", vbr)
                .field("residual_bits", residual_bits)
                .finish(),
            Self::Withdraw { offer_id } => f
                .debug_struct("Withdraw")
                .field("offer_id", offer_id)
                .finish(),
        }
    }
}

/// Canonical reasons for a [`ProtocolMessage::Goodbye`]. Wire vocabulary
/// stays canonical; user-facing rendering lives in `CallEndMessage`.
#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoodbyeReason {
    SessionStopped,
    AudioDeviceError,
    Error,
    None,
    /// The sender's own dial replaced its session in a collision. The replacement is
    /// already established on the sender's side, so a pending offer is re-driven on it.
    SessionReplaced,
    /// The sender's frontend stopped answering the call's observations, so the
    /// sender ended the call. Added last so earlier reasons keep their encoding.
    FrontendUnresponsive,
}

impl GoodbyeReason {
    /// Whether the sender lost its session under the call, which the caller may
    /// then re-drive on a replacement.
    pub(crate) fn is_session_loss(self) -> bool {
        matches!(self, Self::SessionStopped | Self::SessionReplaced)
    }
}

impl std::fmt::Display for GoodbyeReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_fmt(format_args!("{:?}", self))
    }
}

impl From<&Error> for GoodbyeReason {
    fn from(error: &Error) -> Self {
        if error.is_session_stopped() {
            Self::SessionStopped
        } else if error.is_audio_error() {
            Self::AudioDeviceError
        } else if matches!(error.kind, ErrorKind::FrontendUnresponsive) {
            Self::FrontendUnresponsive
        } else {
            Self::Error
        }
    }
}

/// Why a callee answered an offer with [`ProtocolMessage::Reject`].
#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RejectReason {
    /// The callee declined the offer, or could not take it (an invalid offer, or a
    /// room offer for a room it is not in).
    Declined,
    /// The callee's prompt expired before the user answered.
    Unanswered,
}

#[derive(Readable, Writable, Debug, Clone, Default)]
pub(crate) struct AudioHeader {
    pub(crate) sample_rate: u32,
    pub(crate) codec_enabled: bool,
    pub(crate) vbr: bool,
    pub(crate) residual_bits: f64,
}

impl AudioHeader {
    /// Whether a peer plays audio at this rate. The limits keep a peer from choosing the
    /// size of the receiver's resampler, and released versions check the same ones.
    pub(crate) fn accepts_sample_rate(sample_rate: u32) -> bool {
        sample_rate > 8_000 && sample_rate < 128_000
    }

    pub(crate) fn accepts_bits(bits: f64) -> bool {
        (2.0..=8.0).contains(&bits)
    }

    pub(crate) fn is_valid(&self) -> bool {
        Self::accepts_sample_rate(self.sample_rate) && Self::accepts_bits(self.residual_bits)
    }
}

#[derive(Readable, Writable, Clone, Serialize)]
pub(crate) struct Attachment {
    pub(crate) name: String,
    pub(crate) data: Vec<u8>,
}

impl fmt::Debug for Attachment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { name, data } = self;
        f.debug_struct("Attachment")
            .field("name_bytes", &name.len())
            .field("data_bytes", &data.len())
            .finish()
    }
}

#[cfg(test)]
mod tests;
