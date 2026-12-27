use crate::internal::error::{Error, ErrorKind};
use crate::internal::media::EarlyCallState;
use crate::internal::video::{VideoControl, VideoEnvelope};
use iroh::PublicKey;
use iroh::endpoint::Connection;
use serde::Serialize;
use speedy::{Readable, Writable};
use std::fmt;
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
            Self::Withdraw { offer_id } => f
                .debug_struct("Withdraw")
                .field("offer_id", offer_id)
                .finish(),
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
    /// Whether a peer plays audio at this rate. The limits keep a peer from choosing the
    /// size of the receiver's resampler, and released versions check the same ones.
    pub(crate) fn accepts_sample_rate(sample_rate: u32) -> bool {
        sample_rate > 8_000 && sample_rate < 128_000
    }

    pub(crate) fn is_valid(&self) -> bool {
        Self::accepts_sample_rate(self.sample_rate)
            && self.residual_bits <= 8_f64
            && self.residual_bits >= 2_f64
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

pub(crate) enum RoomMessage {
    Join {
        connection: Connection,

        state: EarlyCallState,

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
    use super::{Attachment, AudioHeader, GoodbyeReason, ProtocolMessage, RejectReason};
    use crate::internal::error::{Error, ErrorKind};
    use crate::internal::video::{
        VideoCodec, VideoControl, VideoEnvelope, VideoMediaDescriptor, VideoMessage,
        VideoRejectReason, VideoSessionId, VideoTerminalReason,
    };
    use speedy::{Readable, Writable};

    const AUDIO_HEADER_BYTES: &[u8] = &[
        0x80, 0xbb, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x14, 0x40,
    ];
    const ATTACHMENT_BYTES: &[u8] = &[
        0x02, 0x00, 0x00, 0x00, 0xcf, 0x80, 0x02, 0x00, 0x00, 0x00, 0x00, 0xff,
    ];
    const VIDEO_DESCRIPTOR_BYTES: &[u8] = &[
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x80, 0x02, 0x00,
        0x00, 0xe0, 0x01, 0x00, 0x00,
    ];
    const VIDEO_OFFER_BODY_BYTES: &[u8] = &[
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00,
        0x00, 0x80, 0x02, 0x00, 0x00, 0xe0, 0x01, 0x00, 0x00,
    ];
    const VIDEO_ENVELOPE_BYTES: &[u8] = &[
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
        0x0f, 0x01, 0x01, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x80, 0x02, 0x00, 0x00, 0xe0, 0x01, 0x00,
        0x00,
    ];
    const UNKNOWN_VIDEO_ENVELOPE_BYTES: &[u8] = &[
        0x07, 0x00, 0x00, 0x00, 0xf0, 0xf0, 0xf0, 0xf0, 0xf0, 0xf0, 0xf0, 0xf0, 0xf0, 0xf0, 0xf0,
        0xf0, 0xf0, 0xf0, 0xf0, 0xf0, 0x02, 0x01, 0x04, 0x00, 0x00, 0x00, 0xde, 0xad, 0xbe, 0xef,
    ];

    fn fixed_audio_header() -> AudioHeader {
        AudioHeader {
            sample_rate: 48_000,
            codec_enabled: true,
            vbr: false,
            residual_bits: 5.0,
        }
    }

    fn fixed_attachment() -> Attachment {
        Attachment {
            name: "π".into(),
            data: vec![0x00, 0xff],
        }
    }

    fn fixed_video_descriptor() -> VideoMediaDescriptor {
        VideoMediaDescriptor::display(VideoCodec::Av1, 640, 480)
    }

    fn fixed_video_control() -> VideoControl {
        VideoControl::offer(
            VideoSessionId([
                0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d,
                0x0e, 0x0f,
            ]),
            fixed_video_descriptor(),
        )
    }

    fn assert_audio_header_eq(actual: &AudioHeader, expected: &AudioHeader) {
        assert_eq!(actual.sample_rate, expected.sample_rate);
        assert_eq!(actual.codec_enabled, expected.codec_enabled);
        assert_eq!(actual.vbr, expected.vbr);
        assert_eq!(actual.residual_bits, expected.residual_bits);
    }

    fn assert_attachment_eq(actual: &Attachment, expected: &Attachment) {
        assert_eq!(actual.name, expected.name);
        assert_eq!(actual.data, expected.data);
    }

    fn assert_protocol_message_eq(actual: &ProtocolMessage, expected: &ProtocolMessage) {
        match (actual, expected) {
            (
                ProtocolMessage::Hello {
                    ringtone,
                    audio_header,
                    room_hash,
                    offer_id,
                },
                ProtocolMessage::Hello {
                    ringtone: expected_ringtone,
                    audio_header: expected_audio_header,
                    room_hash: expected_room_hash,
                    offer_id: expected_offer_id,
                },
            ) => {
                assert_eq!(ringtone, expected_ringtone);
                assert_audio_header_eq(audio_header, expected_audio_header);
                assert_eq!(room_hash, expected_room_hash);
                assert_eq!(offer_id, expected_offer_id);
            }
            (
                ProtocolMessage::HelloAck {
                    audio_header,
                    offer_id,
                },
                ProtocolMessage::HelloAck {
                    audio_header: expected_audio_header,
                    offer_id: expected_offer_id,
                },
            ) => {
                assert_audio_header_eq(audio_header, expected_audio_header);
                assert_eq!(offer_id, expected_offer_id);
            }
            (
                ProtocolMessage::Reject { offer_id, reason },
                ProtocolMessage::Reject {
                    offer_id: expected_offer_id,
                    reason: expected_reason,
                },
            ) => {
                assert_eq!(offer_id, expected_offer_id);
                assert_eq!(reason, expected_reason);
            }
            (
                ProtocolMessage::Busy { offer_id },
                ProtocolMessage::Busy {
                    offer_id: expected_offer_id,
                },
            ) => assert_eq!(offer_id, expected_offer_id),
            (
                ProtocolMessage::Goodbye { reason },
                ProtocolMessage::Goodbye {
                    reason: expected_reason,
                },
            ) => assert_eq!(reason, expected_reason),
            (
                ProtocolMessage::Chat { text, attachments },
                ProtocolMessage::Chat {
                    text: expected_text,
                    attachments: expected_attachments,
                },
            ) => {
                assert_eq!(text, expected_text);
                assert_eq!(attachments.len(), expected_attachments.len());
                for (attachment, expected) in attachments.iter().zip(expected_attachments) {
                    assert_attachment_eq(attachment, expected);
                }
            }
            (ProtocolMessage::KeepAlive, ProtocolMessage::KeepAlive) => {}
            (
                ProtocolMessage::Video { envelope },
                ProtocolMessage::Video {
                    envelope: expected_envelope,
                },
            ) => assert_eq!(envelope.open(), expected_envelope.open()),
            (
                ProtocolMessage::Withdraw { offer_id },
                ProtocolMessage::Withdraw {
                    offer_id: expected_offer_id,
                },
            ) => assert_eq!(offer_id, expected_offer_id),
            _ => panic!("decoded message differs from the expected variant: {actual:?}"),
        }
    }

    #[test]
    fn fixed_byte_samples_cover_every_protocol_message() {
        let offer_id = 0x0102_0304_0506_0708;
        let samples: Vec<(ProtocolMessage, &[u8])> = vec![
            (
                ProtocolMessage::Hello {
                    ringtone: Some(vec![0x52]),
                    audio_header: fixed_audio_header(),
                    room_hash: Some(0x1112_1314_1516_1718),
                    offer_id,
                },
                &[
                    0x00, 0x00, 0x00, 0x00, 0x01, 0x01, 0x00, 0x00, 0x00, 0x52, 0x80, 0xbb, 0x00,
                    0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x14, 0x40, 0x01, 0x18,
                    0x17, 0x16, 0x15, 0x14, 0x13, 0x12, 0x11, 0x08, 0x07, 0x06, 0x05, 0x04, 0x03,
                    0x02, 0x01,
                ],
            ),
            (
                ProtocolMessage::HelloAck {
                    audio_header: fixed_audio_header(),
                    offer_id,
                },
                &[
                    0x01, 0x00, 0x00, 0x00, 0x80, 0xbb, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x00, 0x14, 0x40, 0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01,
                ],
            ),
            (
                ProtocolMessage::Reject {
                    offer_id,
                    reason: RejectReason::Unanswered,
                },
                &[
                    0x02, 0x00, 0x00, 0x00, 0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, 0x01,
                    0x00, 0x00, 0x00,
                ],
            ),
            (
                ProtocolMessage::Busy { offer_id },
                &[
                    0x03, 0x00, 0x00, 0x00, 0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01,
                ],
            ),
            (
                ProtocolMessage::Goodbye {
                    reason: GoodbyeReason::FrontendUnresponsive,
                },
                &[0x04, 0x00, 0x00, 0x00, 0x05, 0x00, 0x00, 0x00],
            ),
            (
                ProtocolMessage::Chat {
                    text: "Hi".into(),
                    attachments: vec![fixed_attachment()],
                },
                &[
                    0x05, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x48, 0x69, 0x01, 0x00, 0x00,
                    0x00, 0x02, 0x00, 0x00, 0x00, 0xcf, 0x80, 0x02, 0x00, 0x00, 0x00, 0x00, 0xff,
                ],
            ),
            (ProtocolMessage::KeepAlive, &[0x06, 0x00, 0x00, 0x00]),
            (
                ProtocolMessage::video(fixed_video_control()),
                &[
                    0x07, 0x00, 0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08,
                    0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f, 0x01, 0x01, 0x18, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02,
                    0x00, 0x00, 0x00, 0x80, 0x02, 0x00, 0x00, 0xe0, 0x01, 0x00, 0x00,
                ],
            ),
            (
                ProtocolMessage::Withdraw { offer_id },
                &[
                    0x08, 0x00, 0x00, 0x00, 0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01,
                ],
            ),
        ];

        for (expected, bytes) in samples {
            assert_eq!(
                expected.write_to_vec().unwrap(),
                bytes,
                "encoding {expected:?}"
            );
            let actual = ProtocolMessage::read_from_buffer(bytes)
                .unwrap_or_else(|error| panic!("decoding {expected:?}: {error}"));
            assert_protocol_message_eq(&actual, &expected);
        }
    }

    #[test]
    fn fixed_byte_samples_cover_nested_protocol_structures() {
        let audio_header = fixed_audio_header();
        assert_eq!(audio_header.write_to_vec().unwrap(), AUDIO_HEADER_BYTES);
        assert_audio_header_eq(
            &AudioHeader::read_from_buffer(AUDIO_HEADER_BYTES).unwrap(),
            &audio_header,
        );

        let attachment = fixed_attachment();
        assert_eq!(attachment.write_to_vec().unwrap(), ATTACHMENT_BYTES);
        assert_attachment_eq(
            &Attachment::read_from_buffer(ATTACHMENT_BYTES).unwrap(),
            &attachment,
        );

        let descriptor = fixed_video_descriptor();
        assert_eq!(descriptor.write_to_vec().unwrap(), VIDEO_DESCRIPTOR_BYTES);
        assert_eq!(
            VideoMediaDescriptor::read_from_buffer(VIDEO_DESCRIPTOR_BYTES).unwrap(),
            descriptor
        );

        let envelope = VideoEnvelope::seal(fixed_video_control());
        assert_eq!(envelope.write_to_vec().unwrap(), VIDEO_ENVELOPE_BYTES);
        assert_eq!(
            VideoEnvelope::read_from_buffer(VIDEO_ENVELOPE_BYTES)
                .unwrap()
                .open(),
            envelope.open()
        );

        let bodies: [(VideoMessage, &[u8]); 4] = [
            (fixed_video_control().message(), VIDEO_OFFER_BODY_BYTES),
            (VideoMessage::Ready, &[0x01, 0x00, 0x00, 0x00]),
            (
                VideoMessage::Reject(VideoRejectReason::UnsupportedRevision),
                &[0x02, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00],
            ),
            (
                VideoMessage::Stop(VideoTerminalReason::Teardown),
                &[0x03, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00],
            ),
        ];
        for (expected, bytes) in bodies {
            assert_eq!(expected.write_to_vec().unwrap(), bytes);
            assert_eq!(VideoMessage::read_from_buffer(bytes).unwrap(), expected);
        }
    }

    #[test]
    fn fixed_byte_samples_preserve_an_unknown_newer_video_envelope() {
        let message = ProtocolMessage::read_from_buffer(UNKNOWN_VIDEO_ENVELOPE_BYTES).unwrap();
        let ProtocolMessage::Video { envelope } = &message else {
            panic!("the fixed sample must decode as a video envelope");
        };
        let unreadable = envelope
            .open()
            .expect_err("revision two is newer than this build");

        assert_eq!(unreadable.session_id(), VideoSessionId([0xf0; 16]));
        assert!(unreadable.opens_session());
        assert_eq!(
            message.write_to_vec().unwrap(),
            UNKNOWN_VIDEO_ENVELOPE_BYTES
        );
    }

    /// Every message with `length` bytes in each field that a peer sizes.
    fn messages_with_payloads_of(length: usize) -> Vec<ProtocolMessage> {
        let audio_header = AudioHeader {
            sample_rate: u32::MAX,
            codec_enabled: true,
            vbr: true,
            residual_bits: f64::MIN_POSITIVE,
        };
        let offer_id = u64::MAX;
        // A video body has no constructor for content this build cannot read, so write
        // the envelope's bytes.
        let mut video = 7_u32.to_le_bytes().to_vec();
        video.extend([0xc4; 16]);
        video.extend([u8::MAX, 1]);
        video.extend((length as u32).to_le_bytes());
        video.extend(vec![b'q'; length]);
        vec![
            ProtocolMessage::Hello {
                ringtone: Some(vec![b'q'; length]),
                audio_header: audio_header.clone(),
                room_hash: Some(u64::MAX),
                offer_id,
            },
            ProtocolMessage::HelloAck {
                audio_header,
                offer_id,
            },
            ProtocolMessage::Reject {
                offer_id,
                reason: RejectReason::Unanswered,
            },
            ProtocolMessage::Busy { offer_id },
            ProtocolMessage::Goodbye {
                reason: GoodbyeReason::FrontendUnresponsive,
            },
            ProtocolMessage::Chat {
                text: "q".repeat(length),
                attachments: vec![
                    Attachment {
                        name: "q".repeat(length),
                        data: vec![b'q'; length],
                    };
                    100
                ],
            },
            ProtocolMessage::KeepAlive,
            ProtocolMessage::read_from_buffer(&video).unwrap(),
            ProtocolMessage::Withdraw { offer_id },
        ]
    }

    #[test]
    fn debug_output_describes_payloads_without_copying_them() {
        for message in messages_with_payloads_of(4096) {
            let printed = format!("{message:?}");

            assert!(
                printed.len() <= 256,
                "{} bytes: {}",
                printed.len(),
                &printed[..80]
            );
            for payload in ["qq", "113, 113"] {
                assert!(!printed.contains(payload), "{printed}");
            }
        }
        let chat = ProtocolMessage::Chat {
            text: "Grüße".into(),
            attachments: vec![fixed_attachment(), fixed_attachment()],
        };
        assert_eq!(
            format!("{chat:?}"),
            "Chat { text_bytes: 7, attachments: 2 }"
        );
        let offer = ProtocolMessage::Hello {
            ringtone: Some(vec![0x52; 3]),
            audio_header: fixed_audio_header(),
            room_hash: None,
            offer_id: 7,
        };
        assert_eq!(
            format!("{offer:?}"),
            "Hello { ringtone_bytes: Some(3), audio_header: AudioHeader { sample_rate: 48000, \
             codec_enabled: true, vbr: false, residual_bits: 5.0 }, room_hash: None, offer_id: 7 }"
        );
        assert_eq!(format!("{:?}", ProtocolMessage::KeepAlive), "KeepAlive");
        let attachment = Attachment {
            name: "Gehaltsabrechnung März.pdf".into(),
            data: b"%PDF".to_vec(),
        };
        assert_eq!(
            format!("{attachment:?}"),
            "Attachment { name_bytes: 27, data_bytes: 4 }"
        );
    }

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

    /// A peer sends the header, so each limit is checked at its last valid value and
    /// the first one past it.
    #[test]
    fn an_audio_header_is_valid_only_inside_its_limits() {
        let cases = [
            (8_000, 5.0, false),
            (8_001, 5.0, true),
            (127_999, 5.0, true),
            (128_000, 5.0, false),
            (0, 5.0, false),
            (u32::MAX, 5.0, false),
            (48_000, 2.0, true),
            (48_000, 8.0, true),
            (48_000, 1.999, false),
            (48_000, 8.001, false),
            (48_000, -5.0, false),
            (48_000, f64::NAN, false),
            (48_000, f64::INFINITY, false),
        ];
        for (sample_rate, residual_bits, valid) in cases {
            let header = AudioHeader {
                sample_rate,
                codec_enabled: true,
                vbr: true,
                residual_bits,
            };
            assert_eq!(header.is_valid(), valid, "{header:?}");
        }
        assert!(AudioHeader::accepts_sample_rate(44_100));
        assert!(!AudioHeader::accepts_sample_rate(8_000));
        assert!(!AudioHeader::accepts_sample_rate(128_000));
    }

    /// Only these two reasons let a callee hold its call for the caller's next session.
    #[test]
    fn a_goodbye_reports_a_lost_session_only_for_a_stopped_or_replaced_one() {
        let cases = [
            (GoodbyeReason::SessionStopped, true),
            (GoodbyeReason::SessionReplaced, true),
            (GoodbyeReason::None, false),
            (GoodbyeReason::Error, false),
            (GoodbyeReason::AudioDeviceError, false),
            (GoodbyeReason::FrontendUnresponsive, false),
        ];
        for (reason, session_loss) in cases {
            assert_eq!(reason.is_session_loss(), session_loss, "{reason}");
        }
        assert_eq!(
            GoodbyeReason::SessionReplaced.to_string(),
            "SessionReplaced"
        );
    }

    #[test]
    fn an_error_goodbye_names_the_kind_of_failure() {
        let cases = [
            (ErrorKind::SessionStopped, GoodbyeReason::SessionStopped),
            (
                ErrorKind::AudioOutputStream("device unplugged".to_string()),
                GoodbyeReason::AudioDeviceError,
            ),
            (
                ErrorKind::FrontendUnresponsive,
                GoodbyeReason::FrontendUnresponsive,
            ),
            (ErrorKind::TransportRecv, GoodbyeReason::Error),
        ];
        for (kind, expected) in cases {
            let error = Error::from(kind);
            let ProtocolMessage::Goodbye { reason } = ProtocolMessage::error_goodbye(&error) else {
                panic!("an error goodbye is a goodbye");
            };
            assert_eq!(reason, expected, "{error:?}");
        }
        assert!(matches!(
            ProtocolMessage::goodbye(),
            ProtocolMessage::Goodbye {
                reason: GoodbyeReason::None
            }
        ));
    }

    /// A peer chooses every byte of a frame. Whatever decodes has to encode again, and
    /// nothing else may happen than an error.
    #[test]
    fn truncated_and_corrupted_frames_decode_or_fail_without_a_panic() {
        let mut decoded = 0;
        let mut refused = 0;
        for message in messages_with_payloads_of(3) {
            let bytes = message.write_to_vec().unwrap();
            let mut frames: Vec<Vec<u8>> = (0..bytes.len())
                .map(|length| bytes[..length].to_vec())
                .collect();
            // Lengths, counts, tags and flags all take these values badly.
            for position in 0..bytes.len() {
                for value in [0x00, 0x01, 0x7f, 0x80, 0xff] {
                    let mut frame = bytes.clone();
                    frame[position] = value;
                    frames.push(frame);
                }
            }
            for frame in frames {
                match ProtocolMessage::read_from_buffer(&frame) {
                    Ok(message) => {
                        message.write_to_vec().unwrap();
                        decoded += 1;
                    }
                    Err(_) => refused += 1,
                }
            }
        }
        assert!(
            decoded > 0 && refused > 0,
            "{decoded} decoded, {refused} refused"
        );
    }
}
