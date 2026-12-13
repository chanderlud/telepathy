//! Chat admission for the active direct call. A message is checked against the
//! session frame limit before its attachment bytes are taken, then queued on the
//! call's port for its controller to write.

use crate::internal::SESSION_MAX_FRAME_LENGTH;
use crate::internal::call::port::OutgoingChat;
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::error::{Error, ErrorKind};
use crate::internal::messages::Attachment;
use crate::internal::runtime::TelepathyCore;
use crate::types::ChatMessage;
use speedy::{LittleEndian, Writable, Writer};
use std::mem;
use telepathy_audio::devices::AudioHost;
use tracing::warn;

impl<C, H> TelepathyCore<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Sends a chat message to the peer of the active direct call.
    ///
    /// Chat only travels inside a direct call, on that call's own port. Without an
    /// open port for the receiver this returns [`ErrorKind::NoActiveCall`] instead
    /// of queueing the message for some later call, and a send waiting for
    /// capacity fails the same way when the call ends underneath it.
    pub(crate) async fn send_chat(&self, message: &mut ChatMessage) -> Result<(), Error> {
        if !chat_message_fits_frame(&message.text, &message.attachments) {
            return Err(ErrorKind::AttachmentsTooLarge.into());
        }

        let Some(port) = self.call_port(message.receiver).await else {
            warn!(
                event = "edge_case",
                case = "send_chat_without_active_call",
                peer.id = %message.receiver,
                slot.state = ?self.core_state.call_slot.current()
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

/// Counts a `speedy` encoding without allocating its payload and rejects writes
/// that would exceed the session frame limit.
struct BoundedSizeWriter {
    size: usize,
}

impl BoundedSizeWriter {
    fn new() -> Self {
        Self { size: 0 }
    }
}

impl Writer<LittleEndian> for BoundedSizeWriter {
    fn write_bytes(&mut self, bytes: &[u8]) -> std::result::Result<(), speedy::Error> {
        self.size = self
            .size
            .checked_add(bytes.len())
            .filter(|&size| size <= SESSION_MAX_FRAME_LENGTH)
            .ok_or_else(|| speedy::Error::custom("chat frame exceeds maximum size"))?;
        Ok(())
    }

    fn context(&self) -> &LittleEndian {
        static CONTEXT: LittleEndian = LittleEndian {};
        &CONTEXT
    }

    fn context_mut(&mut self) -> &mut LittleEndian {
        panic!("the bounded size writer does not mutate its serialization context")
    }
}

/// A borrowed representation of the `ProtocolMessage::Chat` wire format.
struct ChatFrame<'a> {
    text: &'a str,
    attachments: &'a [Attachment],
}

impl Writable<LittleEndian> for ChatFrame<'_> {
    fn write_to<T: ?Sized + Writer<LittleEndian>>(
        &self,
        writer: &mut T,
    ) -> std::result::Result<(), speedy::Error> {
        // `Chat` is the sixth `ProtocolMessage` variant and uses Speedy's
        // default u32 enum tag and collection-length encodings.
        writer.write_u32(5)?;
        write_sized_bytes(writer, self.text.as_bytes())?;
        let attachment_count = u32::try_from(self.attachments.len())
            .map_err(|_| speedy::Error::custom("too many chat attachments"))?;
        writer.write_u32(attachment_count)?;
        for attachment in self.attachments {
            write_sized_bytes(writer, attachment.name.as_bytes())?;
            write_sized_bytes(writer, &attachment.data)?;
        }
        Ok(())
    }
}

fn write_sized_bytes<T: ?Sized + Writer<LittleEndian>>(
    writer: &mut T,
    bytes: &[u8],
) -> std::result::Result<(), speedy::Error> {
    let length = u32::try_from(bytes.len())
        .map_err(|_| speedy::Error::custom("chat field exceeds wire length"))?;
    writer.write_u32(length)?;
    writer.write_bytes(bytes)
}

fn chat_message_fits_frame(text: &str, attachments: &[Attachment]) -> bool {
    ChatFrame { text, attachments }
        .write_to(&mut BoundedSizeWriter::new())
        .is_ok()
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
    fn chat_frame_handles_overflow_safe_accumulation() {
        let mut writer = BoundedSizeWriter { size: usize::MAX };

        assert!(writer.write_bytes(&[0]).is_err());
        assert_eq!(writer.size, usize::MAX);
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
}
