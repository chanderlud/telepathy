use super::{AudioInput, AudioOutput};
use crate::error::Error;
use std::sync::Arc;
#[cfg(not(target_family = "wasm"))]
use std::sync::{Condvar, Mutex};
use std::time::Duration;
#[cfg(target_family = "wasm")]
use wasm_sync::{Condvar, Mutex};

/// The smallest ring, 200 ms at 48 kHz. A device can deliver or ask for this much in
/// one callback.
const MIN_RING_FRAMES: usize = 9_600;

/// Longest time [`RingBufferInput::read_into`] parks before it checks the ring
/// again. Producers notify without the mutex, so a notification can be lost.
const READ_WAIT_BOUND: Duration = Duration::from_millis(50);

/// Reads from a ring that the device callback fills. The stream ends once the
/// producer is dropped and the ring is empty.
pub struct RingBufferInput {
    consumer: rtrb::Consumer<f32>,

    notify: Arc<Condvar>,

    /// Holds no data. The condvar needs a mutex to wait on.
    mutex: Mutex<()>,
}

impl RingBufferInput {
    pub fn new(consumer: rtrb::Consumer<f32>, notify: Arc<Condvar>) -> Self {
        Self {
            consumer,
            notify,
            mutex: Mutex::new(()),
        }
    }
}

impl AudioInput for RingBufferInput {
    fn read_into(&mut self, dst: &mut [f32]) -> Result<usize, Error> {
        // Waiting for all of `dst` could wait for more than the ring can hold.
        let available = loop {
            // Read before the samples, so that the last ones are not missed.
            let abandoned = self.consumer.is_abandoned();
            let available = self.consumer.slots();
            if available > 0 {
                break available;
            } else if abandoned {
                return Ok(0); // EOF
            }
            let guard = self.mutex.lock().unwrap();
            drop(self.notify.wait_timeout(guard, READ_WAIT_BOUND).unwrap());
        };
        let chunk = self.consumer.read_chunk(available.min(dst.len()))?;
        let written = chunk.len();
        for (i, o) in chunk.into_iter().zip(dst) {
            *o = i;
        }
        Ok(written)
    }
}

/// Feeds the input ring from the device callback without taking a lock. Dropping
/// it ends the stream.
#[cfg(not(target_family = "wasm"))]
pub(crate) struct RingBufferSender {
    producer: Option<rtrb::Producer<f32>>,
    notify: Arc<Condvar>,
}

#[cfg(not(target_family = "wasm"))]
impl RingBufferSender {
    pub(crate) fn new(producer: rtrb::Producer<f32>, notify: Arc<Condvar>) -> Self {
        Self {
            producer: Some(producer),
            notify,
        }
    }

    /// Writes as many of the `len` samples as fit in the ring and wakes the reader. The
    /// rest are dropped.
    pub(crate) fn write(&mut self, len: usize, samples: impl Iterator<Item = f32>) {
        let Some(producer) = self.producer.as_mut() else {
            return;
        };
        let Ok(chunk) = producer.write_chunk_uninit(len.min(producer.slots())) else {
            return;
        };
        chunk.fill_from_iter(samples);
        self.notify.notify_one();
    }
}

#[cfg(not(target_family = "wasm"))]
impl Drop for RingBufferSender {
    fn drop(&mut self) {
        // Abandon first, then notify: a reader woken in between would
        // otherwise see a live producer and park again (audio-1).
        drop(self.producer.take());
        self.notify.notify_one();
    }
}

/// Writes to a ring that the device callback drains. Samples that do not fit are
/// dropped, because waiting for room would add latency.
pub struct RingBufferOutput {
    producer: rtrb::Producer<f32>,
}

impl RingBufferOutput {
    pub fn new(producer: rtrb::Producer<f32>) -> Self {
        Self { producer }
    }
}

impl AudioOutput for RingBufferOutput {
    fn is_full(&self) -> bool {
        self.producer.slots() == 0
    }

    fn write_samples(&mut self, samples: &[f32]) -> Result<usize, Error> {
        let available = self.producer.slots();
        if available == 0 {
            return Ok(samples.len());
        }

        let to_write = samples.len().min(available);
        match self.producer.write_chunk_uninit(to_write) {
            Ok(chunk) => {
                chunk.fill_from_iter(samples[..to_write].iter().copied());
                Ok(samples.len() - to_write)
            }
            Err(_) => Ok(samples.len()),
        }
    }
}

/// How many frames a ring holds between a device and its processor: 200 ms at the
/// device's rate.
pub(crate) fn ring_frames(sample_rate: u32) -> usize {
    (sample_rate as usize / 5).max(MIN_RING_FRAMES)
}

#[cfg(test)]
#[cfg(not(target_family = "wasm"))]
mod tests;
