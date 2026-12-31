use super::{chat_is_within_limits, chat_message_fits_frame};
use crate::engine::SESSION_MAX_FRAME_LENGTH;
use crate::engine::session::messages::{Attachment, ProtocolMessage};
use speedy::Writable;

#[test]
fn chat_frame_accepts_exact_limit_attachment_metadata() {
    // Enum tag, text length, attachment count, attachment name length, and
    // attachment data length are each encoded as u32.
    const METADATA_LENGTH: usize = 5 * size_of::<u32>();
    let attachments = [Attachment {
        name: "m".repeat(SESSION_MAX_FRAME_LENGTH - METADATA_LENGTH),
        data: Vec::new(),
    }];

    assert!(chat_message_fits_frame("", &attachments));
    assert_eq!(
        ProtocolMessage::Chat {
            text: String::new(),
            attachments: attachments.into(),
        }
        .write_to_vec()
        .unwrap()
        .len(),
        SESSION_MAX_FRAME_LENGTH
    );
}

#[test]
fn chat_frame_rejects_oversized_text() {
    let text = "x".repeat(SESSION_MAX_FRAME_LENGTH - 11);

    assert!(!chat_message_fits_frame(&text, &[]));
}

#[test]
fn chat_frame_rejects_oversized_attachment_name() {
    let attachment = Attachment {
        name: "n".repeat(SESSION_MAX_FRAME_LENGTH),
        data: Vec::new(),
    };

    assert!(!chat_message_fits_frame("", &[attachment]));
}

#[test]
fn chat_frame_accounts_for_all_attachments() {
    let attachment = || Attachment {
        name: "quarter.bin".to_string(),
        data: vec![7; SESSION_MAX_FRAME_LENGTH / 2],
    };

    assert!(!chat_message_fits_frame("", &[attachment(), attachment()]));
}

#[test]
fn chat_frame_rejects_very_large_payload_without_copying_it() {
    let data = vec![0xA5; SESSION_MAX_FRAME_LENGTH * 8];
    let attachments = [Attachment {
        name: "archive.bin".to_string(),
        data,
    }];
    let original_data = attachments[0].data.as_ptr();

    assert!(!chat_message_fits_frame("", &attachments));
    assert_eq!(attachments[0].data.as_ptr(), original_data);
    assert_eq!(attachments[0].data.len(), SESSION_MAX_FRAME_LENGTH * 8);
}

/// A message with text and two attachments that encodes to exactly `length` bytes.
fn message_of_encoded_length(length: usize) -> (String, Vec<Attachment>) {
    // Enum tag, text length and attachment count, then two lengths per attachment.
    const METADATA_LENGTH: usize = (3 + 2 * 2) * size_of::<u32>();
    let text = "Größe".to_string();
    let name = "kürzel.txt".to_string();
    let data_length = length - METADATA_LENGTH - text.len() - 2 * name.len();
    let attachments = vec![
        Attachment {
            name: name.clone(),
            data: vec![0x3c; data_length / 2],
        },
        Attachment {
            name,
            data: vec![0x3c; data_length - data_length / 2],
        },
    ];
    (text, attachments)
}

#[test]
fn chat_frame_takes_exactly_its_limit_and_not_a_byte_more() {
    for (length, fits) in [
        (SESSION_MAX_FRAME_LENGTH, true),
        (SESSION_MAX_FRAME_LENGTH + 1, false),
    ] {
        let (text, attachments) = message_of_encoded_length(length);
        assert_eq!(chat_message_fits_frame(&text, &attachments), fits);
        let encoded = ProtocolMessage::Chat { text, attachments };
        assert_eq!(encoded.write_to_vec().unwrap().len(), length);
    }
}

/// Each limit holds on its own, at its last allowed value and one past it.
#[test]
fn a_message_is_within_limits_only_if_its_text_count_and_names_all_are() {
    let attachments = |count: usize, name_length: usize| {
        vec![
            Attachment {
                name: "ñ".repeat(name_length / 2) + &"n".repeat(name_length % 2),
                data: Vec::new(),
            };
            count
        ]
    };
    let text = |length: usize| "t".repeat(length);
    let cases = [
        (65_536, 50, 1024, true),
        (65_537, 50, 1024, false),
        (65_536, 51, 1024, false),
        (65_536, 50, 1025, false),
        (65_537, 0, 0, false),
        (0, 51, 0, false),
        (0, 1, 1025, false),
        (0, 0, 0, true),
    ];
    for (text_length, count, name_length, within) in cases {
        assert_eq!(
            chat_is_within_limits(&text(text_length), &attachments(count, name_length)),
            within,
            "{text_length} bytes of text, {count} attachments, names of {name_length} bytes"
        );
    }
}
