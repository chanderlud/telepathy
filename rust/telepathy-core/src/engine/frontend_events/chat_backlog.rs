//! How much chat of one call the frontend may leave unanswered.

use crate::engine::SESSION_MAX_FRAME_LENGTH;
use crate::types::ReceivedChat;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::AcqRel};
use tokio_util::sync::CancellationToken;
use tracing::error;

/// Unanswered chat deliveries one call may have before the frontend counts as
/// unresponsive.
pub(super) const MAX_UNANSWERED_CHAT_MESSAGES: usize = 100;

/// Unanswered chat bytes (text and attachments) one call may have outstanding:
/// four maximum-size frames.
pub(super) const MAX_UNANSWERED_CHAT_BYTES: usize = 4 * SESSION_MAX_FRAME_LENGTH;

/// The chat deliveries of one direct call that the frontend has not answered.
#[derive(Clone, Default)]
pub(crate) struct ChatBacklog {
    pub(super) inner: Arc<BacklogState>,
}

impl ChatBacklog {
    /// Resolves once the frontend has fallen too far behind on this call's chat.
    pub(crate) async fn overflowed(&self) {
        self.inner.overflowed.cancelled().await;
    }

    pub(super) fn charge(&self, message: &ReceivedChat) -> ChatCharge {
        let bytes = message.text.len()
            + message
                .attachments
                .iter()
                .map(|attachment| attachment.name.len() + attachment.data.len())
                .sum::<usize>();
        let state = &self.inner;
        let messages = state.messages.fetch_add(1, AcqRel) + 1;
        let total_bytes = state.bytes.fetch_add(bytes, AcqRel) + bytes;
        if (messages > MAX_UNANSWERED_CHAT_MESSAGES || total_bytes > MAX_UNANSWERED_CHAT_BYTES)
            && !state.overflowed.is_cancelled()
        {
            error!(
                event = "frontend_chat_backlog_overflow",
                unanswered_messages = messages,
                unanswered_bytes = total_bytes,
                "the frontend stopped answering chat deliveries; ending the call"
            );
            state.overflowed.cancel();
        }
        ChatCharge {
            backlog: Arc::clone(&self.inner),
            bytes,
        }
    }
}

#[derive(Default)]
pub(super) struct BacklogState {
    messages: AtomicUsize,
    bytes: AtomicUsize,
    pub(super) overflowed: CancellationToken,
}

/// One unanswered chat delivery. Dropping it, when the frontend answers or the
/// delivery is abandoned, returns its share of the backlog.
pub(super) struct ChatCharge {
    backlog: Arc<BacklogState>,
    bytes: usize,
}

impl Drop for ChatCharge {
    fn drop(&mut self) {
        self.backlog.messages.fetch_sub(1, AcqRel);
        self.backlog.bytes.fetch_sub(self.bytes, AcqRel);
    }
}
