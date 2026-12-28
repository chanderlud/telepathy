//! Chat admission for the active direct call.

use crate::internal::SESSION_MAX_FRAME_LENGTH;
use crate::internal::call::port::{CallPorts, OutgoingChat};
use crate::internal::error::{Error, ErrorKind};
use crate::internal::messages::Attachment;
use crate::types::ChatMessage;
#[cfg(test)]
use speedy::Writable;
use std::mem;
use tracing::warn;

/// The most text one message can have, in bytes. The frontend lays out all of it
/// at once, and the time that takes grows faster than the text.
const MAX_CHAT_TEXT_LENGTH: usize = 64 * 1024;
/// An empty attachment takes only a few bytes, so the frame limit alone would
/// admit hundreds of thousands.
const MAX_CHAT_ATTACHMENTS: usize = 50;
/// The longest attachment name, in bytes.
const MAX_ATTACHMENT_NAME_LENGTH: usize = 1024;

impl CallPorts {
    /// Fails with [`ErrorKind::NoActiveCall`] when no call with the receiver has an open
    /// port, also when the call ends while the send waits for capacity.
    pub(crate) async fn send_chat(&self, message: &mut ChatMessage) -> Result<(), Error> {
        if !chat_is_within_limits(&message.text, &message.attachments) {
            return Err(ErrorKind::ChatOverLimits.into());
        }
        if !chat_message_fits_frame(&message.text, &message.attachments) {
            return Err(ErrorKind::AttachmentsTooLarge.into());
        }

        let Some(port) = self.open_port(message.receiver).await else {
            warn!(
                event = "edge_case",
                case = "send_chat_without_active_call",
                peer.id = %message.receiver,
                slot.state = ?self.call_slot.current()
            );
            return Err(ErrorKind::NoActiveCall.into());
        };

        // take the data out of each attachment. the frontend doesn't need it
        let attachments = message
            .attachments
            .iter_mut()
            .map(|attachment| Attachment {
                name: attachment.name.clone(),
                data: mem::take(&mut attachment.data),
            })
            .collect();

        port.send_chat(OutgoingChat::new(message.text.clone(), attachments))
            .await
    }
}

fn chat_message_fits_frame(text: &str, attachments: &[Attachment]) -> bool {
    // Enum tag, text length, and attachment count, then each name and data length.
    let metadata = 3 * size_of::<u32>() as u64;
    let attachment_metadata = 2 * size_of::<u32>() as u64;
    let size = attachments
        .iter()
        .try_fold(metadata + text.len() as u64, |size, attachment| {
            size.checked_add(attachment_metadata)
                .and_then(|size| size.checked_add(attachment.name.len() as u64))
                .and_then(|size| size.checked_add(attachment.data.len() as u64))
        });
    size.is_some_and(|size| size <= SESSION_MAX_FRAME_LENGTH as u64)
}

/// Whether a message is small enough for a frontend to show, on either side.
pub(crate) fn chat_is_within_limits(text: &str, attachments: &[Attachment]) -> bool {
    text.len() <= MAX_CHAT_TEXT_LENGTH
        && attachments.len() <= MAX_CHAT_ATTACHMENTS
        && attachments
            .iter()
            .all(|attachment| attachment.name.len() <= MAX_ATTACHMENT_NAME_LENGTH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::messages::ProtocolMessage;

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
}
