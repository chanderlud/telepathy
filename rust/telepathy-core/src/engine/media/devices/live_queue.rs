//! The queues between the audio processors and the network.

use bytes::Bytes;
use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use telepathy_audio::FRAME_SIZE;
use telepathy_audio::io::{AudioDataSink, AudioDataSource, ClosedOrFailed};
use tokio::sync::watch;

pub(crate) type OutputRoute = watch::Receiver<kanal::Sender<Bytes>>;

pub(crate) struct InputRoute {
    changes: watch::Receiver<kanal::AsyncReceiver<Bytes>>,
    current: kanal::AsyncReceiver<Bytes>,
}

impl InputRoute {
    pub(crate) fn new(mut changes: watch::Receiver<kanal::AsyncReceiver<Bytes>>) -> Self {
        let current = changes.borrow_and_update().clone();
        Self { changes, current }
    }

    pub(crate) async fn recv(&mut self) -> Option<Bytes> {
        loop {
            tokio::select! {
                biased;
                changed = self.changes.changed() => changed.ok()?,
                frame = self.current.recv() => match frame {
                    Ok(frame) => return Some(frame),
                    // A failing device can close its queue before a switch retires its error.
                    Err(_) => self.changes.changed().await.ok()?,
                }
            }
            self.current = self.changes.borrow_and_update().clone();
        }
    }
}

pub(super) struct KanalSink {
    sender: kanal::Sender<Bytes>,
    header_size: usize,
    stream_retired: Arc<AtomicBool>,
}

impl KanalSink {
    pub(super) fn new(
        sender: kanal::AsyncSender<Bytes>,
        header_size: usize,
        stream_retired: Arc<AtomicBool>,
    ) -> Self {
        Self {
            sender: sender.to_sync(),
            header_size,
            stream_retired,
        }
    }
}

impl AudioDataSink for KanalSink {
    fn header_size(&self) -> usize {
        self.header_size
    }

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

pub(crate) enum Playback {
    Queued,
    Dropped,
    Closed,
}

/// How many frames can wait between an audio processor and the network: a second of audio.
/// Older audio is not worth playing, so new frames are dropped until the reader catches up.
pub(super) fn live_queue_frames(sample_rate: u32) -> usize {
    (sample_rate as usize / FRAME_SIZE).max(1)
}

pub(crate) fn play(route: &OutputRoute, frame: Bytes) -> Playback {
    match route.borrow().try_send(frame) {
        Ok(true) => Playback::Queued,
        // A processor can stop while the call is still switching speakers.
        Err(_) if route.has_changed().is_err() => Playback::Closed,
        Ok(false) | Err(_) => Playback::Dropped,
    }
}
