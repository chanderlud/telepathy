//! The queues between the audio processors and the network.

use bytes::Bytes;
use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use telepathy_audio::FRAME_SIZE;
use telepathy_audio::io::{AudioDataSink, AudioDataSource, traits::ClosedOrFailed};

pub(super) struct KanalSink {
    sender: kanal::Sender<Bytes>,
    stream_retired: Arc<AtomicBool>,
}

impl KanalSink {
    /// Closes once `stream_retired` is set, so that a microphone which was opened again
    /// does not send the end of its old stream into the new one.
    pub(super) fn new(sender: kanal::AsyncSender<Bytes>, stream_retired: Arc<AtomicBool>) -> Self {
        Self {
            sender: sender.to_sync(),
            stream_retired,
        }
    }
}

impl AudioDataSink for KanalSink {
    fn send(&self, data: Bytes) -> std::result::Result<(), ClosedOrFailed> {
        if self.stream_retired.load(Relaxed) {
            return Err(ClosedOrFailed::Closed);
        }
        // The frame is dropped when the queue is full. Waiting would stall the device.
        self.sender
            .try_send(data)
            .map(|_queued| ())
            .map_err(|_| ClosedOrFailed::Closed)
    }
}

/// The frames for one stream of a speaker. A stream that is opened in its place reads from
/// the same queue.
pub(super) struct KanalSource {
    receiver: kanal::Receiver<Bytes>,
    stream_retired: Arc<AtomicBool>,
    started: Cell<bool>,
}

impl KanalSource {
    /// Closes once `stream_retired` is set, at the cost of the frame it then receives.
    pub(super) fn new(receiver: kanal::Receiver<Bytes>, stream_retired: Arc<AtomicBool>) -> Self {
        Self {
            receiver,
            stream_retired,
            started: Cell::new(false),
        }
    }
}

impl AudioDataSource for KanalSource {
    fn recv(&self) -> std::result::Result<Bytes, ClosedOrFailed> {
        // What arrived while the device opened would delay the rest of the call.
        if !self.started.replace(true) {
            while let Ok(Some(_)) = self.receiver.try_recv() {}
        }
        let frame = self.receiver.recv().map_err(|_| ClosedOrFailed::Closed)?;
        if self.stream_retired.load(Relaxed) {
            return Err(ClosedOrFailed::Closed);
        }
        Ok(frame)
    }
}

/// How many frames can wait between an audio processor and the network: a second of audio.
/// Older audio is not worth playing, so new frames are dropped until the reader catches up.
pub(super) fn live_queue_frames(sample_rate: u32) -> usize {
    (sample_rate as usize / FRAME_SIZE).max(1)
}
