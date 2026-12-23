use crate::internal::error::{Error, ErrorKind};
use crate::internal::media::EarlyCallState;
use crate::internal::video::{VideoControl, VideoEnvelope};
use iroh::PublicKey;
use iroh::endpoint::Connection;
use serde::Serialize;
use speedy::{Readable, Writable};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;
use uuid::Uuid;

/// Canonical reasons for a [`ProtocolMessage::Goodbye`]. Wire vocabulary
/// stays canonical; user-facing rendering lives in `CallEndMessage`.
#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoodbyeReason {
    SessionStopped,
    AudioDeviceError,
    Error,
    None,
    /// The sender's session lost a simultaneous-dial collision to its own outbound
    /// dial. The replacement connection is already established on the sender's side,
    /// so a pending call offer is re-driven on it rather than ended.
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

/// Why a callee answered an offer with [`ProtocolMessage::Reject`].
#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RejectReason {
    /// The callee declined the offer, or could not take it (an invalid offer, or a
    /// room offer for a room it is not in).
    Declined,
    /// The callee's prompt expired before the user answered.
    Unanswered,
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

#[derive(Readable, Writable, Debug, Clone)]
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
    /// The caller gave up on the offer `offer_id` before it was answered (it hung up
    /// or its deadline passed). The callee closes the prompt for that offer, on
    /// whichever session of the peer holds it.
    Withdraw {
        offer_id: u64,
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

#[derive(Readable, Writable, Debug, Clone, Default)]
pub(crate) struct AudioHeader {
    pub(crate) sample_rate: u32,
    pub(crate) codec_enabled: bool,
    pub(crate) vbr: bool,
    pub(crate) residual_bits: f64,
}

impl AudioHeader {
    pub(crate) fn is_valid(&self) -> bool {
        self.sample_rate < 128_000
            && self.sample_rate > 8_000
            && self.residual_bits <= 8_f64
            && self.residual_bits >= 2_f64
    }
}

#[derive(Readable, Writable, Debug, Clone, Serialize)]
pub(crate) struct Attachment {
    pub(crate) name: String,
    pub(crate) data: Vec<u8>,
}

pub(crate) enum RoomMessage {
    Join {
        /// established audio transport
        connection: Connection,

        /// established early call state
        state: EarlyCallState,

        /// ID for the corresponding session
        session_id: Uuid,

        terminal_sender: UnboundedSender<RoomControl>,

        admission_sender: oneshot::Sender<RoomJoinAdmission>,
    },
    Leave {
        peer: PublicKey,
        /// [`Connection::stable_id`] for the transport being torn down.
        connection_id: usize,
    },
}

pub(crate) enum RoomControl {
    Goodbye(GoodbyeReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RoomJoinAdmission {
    Admitted,
    Aborted,
}

#[cfg(test)]
mod tests {
    use super::ProtocolMessage;
    use crate::internal::video::{
        VideoCodec, VideoControl, VideoMediaDescriptor, VideoRejectReason, VideoSessionId,
        VideoTerminalReason,
    };
    use speedy::{Readable, Writable};

    #[test]
    fn video_controls_round_trip_inside_call_messages() {
        let session_id = VideoSessionId::new();
        for control in [
            VideoControl::offer(
                session_id,
                VideoMediaDescriptor::display(VideoCodec::H264, 1920, 1080),
            ),
            VideoControl::ready(session_id),
            VideoControl::reject(session_id, VideoRejectReason::UnsupportedCodec),
            VideoControl::stop(session_id, VideoTerminalReason::Stopped),
        ] {
            let encoded = ProtocolMessage::video(control).write_to_vec().unwrap();
            let ProtocolMessage::Video { envelope } =
                ProtocolMessage::read_from_buffer(&encoded).unwrap()
            else {
                panic!("video control must remain a video message");
            };
            assert_eq!(envelope.open(), Ok(control));
        }
    }
}
