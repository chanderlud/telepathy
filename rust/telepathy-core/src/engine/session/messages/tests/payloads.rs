//! What a peer can put into a message.

use super::{fixed_attachment, fixed_audio_header};
use crate::engine::session::messages::{
    Attachment, AudioHeader, GoodbyeReason, ProtocolMessage, RejectReason,
};
use speedy::{Readable, Writable};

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
