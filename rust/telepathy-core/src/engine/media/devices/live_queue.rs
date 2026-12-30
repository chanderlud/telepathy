//! The queues between the audio processors and the network.

use bytes::Bytes;
use telepathy_audio::FRAME_SIZE;
use telepathy_audio::io::{AudioDataSink, AudioDataSource, traits::ClosedOrFailed};

pub(super) struct KanalSink {
    sender: kanal::Sender<Bytes>,
}

impl KanalSink {
    pub(super) fn new(sender: kanal::AsyncSender<Bytes>) -> Self {
        Self {
            sender: sender.to_sync(),
        }
    }
}

impl AudioDataSink for KanalSink {
    fn send(&self, data: Bytes) -> std::result::Result<(), ClosedOrFailed> {
        // The frame is dropped when the queue is full. Waiting would stall the device.
        self.sender
            .try_send(data)
            .map(|_queued| ())
            .map_err(|_| ClosedOrFailed::Closed)
    }
}

pub(super) struct KanalSource {
    receiver: kanal::Receiver<Bytes>,
}

impl KanalSource {
    pub(super) fn new(receiver: kanal::Receiver<Bytes>) -> Self {
        Self { receiver }
    }
}

impl AudioDataSource for KanalSource {
    fn recv(&self) -> std::result::Result<Bytes, ClosedOrFailed> {
        self.receiver.recv().map_err(|_| ClosedOrFailed::Closed)
    }
}

/// How many frames can wait between an audio processor and the network: a second of audio.
/// Older audio is not worth playing, so new frames are dropped until the reader catches up.
pub(super) fn live_queue_frames(sample_rate: u32) -> usize {
    (sample_rate as usize / FRAME_SIZE).max(1)
}
