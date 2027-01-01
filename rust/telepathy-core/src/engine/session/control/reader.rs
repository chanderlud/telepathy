//! Reads the control stream in the order the peer wrote it.

use crate::engine::Result;
use crate::engine::session::messages::ProtocolMessage;
use crate::engine::session::{control_codec, read_message};
use iroh::endpoint::RecvStream;
use std::collections::VecDeque;
use tokio_util::codec::{FramedRead, LengthDelimitedCodec};

/// The receiving half of a session's control stream. A deferred candidate reads ahead
/// while it waits for promotion. [`Self::next`] returns what it held first, so no later
/// message overtakes it.
pub(crate) struct ControlReader {
    frames: FramedRead<RecvStream, LengthDelimitedCodec>,
    /// Messages read before promotion, oldest first: at most an offer and the message
    /// after it.
    held: VecDeque<ProtocolMessage>,
}

impl ControlReader {
    pub(crate) fn new(recv: RecvStream) -> Self {
        Self {
            frames: FramedRead::new(recv, control_codec()),
            held: VecDeque::new(),
        }
    }

    /// The next message the peer wrote. Dropping the returned future loses nothing.
    pub(crate) async fn next(&mut self) -> Result<ProtocolMessage> {
        match self.held.pop_front() {
            Some(message) => Ok(message),
            None => read_message(&mut self.frames).await,
        }
    }

    /// Reads the message after the ones held, for a deferred candidate that must not
    /// negotiate yet. The caller holds it or answers it.
    pub(in crate::engine::session) async fn read_ahead(&mut self) -> Result<ProtocolMessage> {
        read_message(&mut self.frames).await
    }

    /// Keeps a message read ahead for the reader that follows promotion.
    pub(in crate::engine::session) fn hold(&mut self, message: ProtocolMessage) {
        self.held.push_back(message);
    }

    /// Gives back the message [`Self::next`] returned last, so that it returns it again.
    pub(crate) fn put_back(&mut self, message: ProtocolMessage) {
        self.held.push_front(message);
    }

    /// The offer held first, if a message is held and it is an offer.
    pub(in crate::engine::session) fn held_offer(&self) -> Option<u64> {
        match self.held.front() {
            Some(ProtocolMessage::Hello { offer_id, .. }) => Some(*offer_id),
            _ => None,
        }
    }

    /// Forgets what is held, when the caller withdrew the offer held.
    pub(in crate::engine::session) fn forget_held(&mut self) {
        self.held.clear();
    }
}
