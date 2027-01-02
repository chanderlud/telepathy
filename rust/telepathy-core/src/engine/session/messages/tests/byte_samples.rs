//! The encoding of every message, which released apps read and write.

use super::{fixed_attachment, fixed_audio_header};
use crate::engine::session::messages::{
    Attachment, AudioHeader, GoodbyeReason, ProtocolMessage, RejectReason,
};
use crate::engine::video::{
    VideoCodec, VideoControl, VideoEnvelope, VideoMediaDescriptor, VideoMessage, VideoRejectReason,
    VideoSessionId, VideoTerminalReason,
};
use speedy::{Readable, Writable};

const AUDIO_HEADER_BYTES: &[u8] = &[
    0x80, 0xbb, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x14, 0x40,
];

const ATTACHMENT_BYTES: &[u8] = &[
    0x02, 0x00, 0x00, 0x00, 0xcf, 0x80, 0x02, 0x00, 0x00, 0x00, 0x00, 0xff,
];

const VIDEO_DESCRIPTOR_BYTES: &[u8] = &[
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x80, 0x02, 0x00, 0x00,
    0xe0, 0x01, 0x00, 0x00,
];

const VIDEO_OFFER_BODY_BYTES: &[u8] = &[
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00,
    0x80, 0x02, 0x00, 0x00, 0xe0, 0x01, 0x00, 0x00,
];

const VIDEO_ENVELOPE_BYTES: &[u8] = &[
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
    0x01, 0x01, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x80, 0x02, 0x00, 0x00, 0xe0, 0x01, 0x00, 0x00,
];

const UNKNOWN_VIDEO_ENVELOPE_BYTES: &[u8] = &[
    0x07, 0x00, 0x00, 0x00, 0xf0, 0xf0, 0xf0, 0xf0, 0xf0, 0xf0, 0xf0, 0xf0, 0xf0, 0xf0, 0xf0, 0xf0,
    0xf0, 0xf0, 0xf0, 0xf0, 0x02, 0x01, 0x04, 0x00, 0x00, 0x00, 0xde, 0xad, 0xbe, 0xef,
];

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
        (
            ProtocolMessage::AudioConfig {
                codec_enabled,
                vbr,
                residual_bits,
            },
            ProtocolMessage::AudioConfig {
                codec_enabled: enabled,
                vbr: variable,
                residual_bits: bits,
            },
        ) => assert_eq!(
            (codec_enabled, vbr, residual_bits),
            (enabled, variable, bits)
        ),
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
                0x00, 0x00, 0x00, 0x00, 0x01, 0x01, 0x00, 0x00, 0x00, 0x52, 0x80, 0xbb, 0x00, 0x00,
                0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x14, 0x40, 0x01, 0x18, 0x17, 0x16,
                0x15, 0x14, 0x13, 0x12, 0x11, 0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01,
            ],
        ),
        (
            ProtocolMessage::HelloAck {
                audio_header: fixed_audio_header(),
                offer_id,
            },
            &[
                0x01, 0x00, 0x00, 0x00, 0x80, 0xbb, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x14, 0x40, 0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01,
            ],
        ),
        (
            ProtocolMessage::Reject {
                offer_id,
                reason: RejectReason::Unanswered,
            },
            &[
                0x02, 0x00, 0x00, 0x00, 0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, 0x01, 0x00,
                0x00, 0x00,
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
                0x05, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x48, 0x69, 0x01, 0x00, 0x00, 0x00,
                0x02, 0x00, 0x00, 0x00, 0xcf, 0x80, 0x02, 0x00, 0x00, 0x00, 0x00, 0xff,
            ],
        ),
        (ProtocolMessage::KeepAlive, &[0x06, 0x00, 0x00, 0x00]),
        (
            ProtocolMessage::video(fixed_video_control()),
            &[
                0x07, 0x00, 0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09,
                0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f, 0x01, 0x01, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00,
                0x80, 0x02, 0x00, 0x00, 0xe0, 0x01, 0x00, 0x00,
            ],
        ),
        (
            ProtocolMessage::Withdraw { offer_id },
            &[
                0x08, 0x00, 0x00, 0x00, 0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01,
            ],
        ),
        (
            ProtocolMessage::AudioConfig {
                codec_enabled: true,
                vbr: false,
                residual_bits: 5.0,
            },
            &[9, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0x14, 0x40],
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
