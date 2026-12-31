//! Chat admission for the active direct call.

use crate::engine::SESSION_MAX_FRAME_LENGTH;
use crate::engine::call::port::{CallPorts, OutgoingChat};
use crate::engine::error::{Error, ErrorKind};
use crate::engine::session::messages::Attachment;
use crate::types::ChatMessage;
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
mod tests;
