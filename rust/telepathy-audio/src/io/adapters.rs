//! [`AudioDataSink`] and [`AudioDataSource`] for `std::sync::mpsc` channels.

use crate::io::{AudioDataSink, AudioDataSource, ClosedOrFailed};
use bytes::Bytes;
use std::sync::mpsc;

/// Sends the frames of an input stream to a channel.
#[derive(Clone)]
pub struct MpscSink(mpsc::Sender<Bytes>);

impl MpscSink {
    /// Frames queue in the channel without a limit if the receiver falls behind.
    pub fn new(sender: mpsc::Sender<Bytes>) -> Self {
        Self(sender)
    }
}

impl AudioDataSink for MpscSink {
    fn send(&self, data: Bytes) -> Result<(), ClosedOrFailed> {
        self.0.send(data).map_err(|_| ClosedOrFailed::Closed)
    }
}

/// Plays the frames that arrive on a channel.
pub struct MpscSource(mpsc::Receiver<Bytes>);

impl MpscSource {
    /// The output stream's processor ends once every sender is dropped.
    pub fn new(receiver: mpsc::Receiver<Bytes>) -> Self {
        Self(receiver)
    }
}

impl AudioDataSource for MpscSource {
    fn recv(&self) -> Result<Bytes, ClosedOrFailed> {
        self.0.recv().map_err(|_| ClosedOrFailed::Closed)
    }
}
