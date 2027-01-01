//! [`AudioDataSink`] and [`AudioDataSource`] for `std::sync::mpsc` channels.

use crate::io::traits::{AudioDataSink, AudioDataSource, ClosedOrFailed};
use bytes::Bytes;
use std::sync::mpsc;

#[derive(Clone)]
pub struct MpscSink(mpsc::Sender<Bytes>);

impl MpscSink {
    pub fn new(sender: mpsc::Sender<Bytes>) -> Self {
        Self(sender)
    }
}

impl AudioDataSink for MpscSink {
    fn send(&self, data: Bytes) -> Result<(), ClosedOrFailed> {
        self.0.send(data).map_err(|_| ClosedOrFailed::Closed)
    }
}

pub struct MpscSource(mpsc::Receiver<Bytes>);

impl MpscSource {
    pub fn new(receiver: mpsc::Receiver<Bytes>) -> Self {
        Self(receiver)
    }
}

impl AudioDataSource for MpscSource {
    fn recv(&self) -> Result<Bytes, ClosedOrFailed> {
        self.0.recv().map_err(|_| ClosedOrFailed::Closed)
    }
}
