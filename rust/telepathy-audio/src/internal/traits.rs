//! Audio input/output traits and platform-specific implementations.
//!
//! This module defines the core traits for audio input and output operations,
//! along with platform-specific implementations using ring buffers and web audio.
//!
//! ## Traits
//!
//! - [`AudioInput`] - Trait for reading audio samples from a source
//! - [`AudioOutput`] - Trait for writing audio samples to a destination
//!
//! ## Implementations
//!
//! - [`RingBufferInput`] - Lock-free ring buffer input for native platforms (uses rtrb)
//! - [`RingBufferOutput`] - Lock-free ring buffer output for native platforms (uses rtrb)
//! - `WebOutput` - Shared buffer output for WASM (uses `Arc<Mutex<Vec<f32>>>`)
//!
//! ## Buffer Size
//!
//! [`CHANNEL_SIZE`] (2,400 samples) defines the buffer capacity for audio buffers.
//! At 48kHz, this represents 50ms of audio data.

use crate::error::Error;
use std::sync::Arc;
#[cfg(not(target_family = "wasm"))]
use std::sync::{Condvar, Mutex};
use std::time::Duration;
#[cfg(target_family = "wasm")]
use wasm_sync::{Condvar, Mutex};

/// Buffer size for audio data (2,400 samples).
///
/// This value is used as the capacity for:
/// - Native: rtrb ring buffer capacity (input and output)
/// - WASM: WebOutput shared buffer maximum size
///
/// At 48kHz sample rate, this represents 50ms of audio (2400 / 48000 = 0.05s).
pub const CHANNEL_SIZE: usize = 2_400;

/// Longest time [`RingBufferInput::read_into`] parks before it re-checks the
/// ring for samples and for an abandoned producer.
///
/// Producers notify after every write and on drop, so the bound only matters
/// when a notification is lost: it then costs one poll instead of parking the
/// processor thread forever.
const READ_WAIT_BOUND: Duration = Duration::from_millis(50);

/// Trait for reading audio samples from an input source.
pub trait AudioInput {
    /// Attempts to fill `dst` with samples.
    ///
    /// Returns:
    /// - `Ok(n)`: number of samples written (0 means end-of-stream)
    /// - `Err(_)`: an error occurred during reading
    fn read_into(&mut self, dst: &mut [f32]) -> Result<usize, Error>;
}

/// Trait for writing audio samples to an output destination.
pub trait AudioOutput {
    /// Returns true if pushing more audio would overflow / backlog too much.
    fn is_full(&self) -> bool;

    /// Writes as many samples as it can.
    /// Returns how many samples were dropped (loss).
    fn write_samples(&mut self, samples: &[f32]) -> Result<usize, Error>;
}

/// Lock-free ring buffer audio input for native platforms.
///
/// Uses `rtrb::Consumer` with the chunks API for efficient bulk reads,
/// reducing per-sample overhead compared to channel-based approaches.
///
/// ## Blocking Behavior
///
/// The `read_into` implementation blocks using a `Condvar` when insufficient
/// samples are available. This is appropriate for the non-real-time processor
/// thread and prevents busy-waiting. The producer (audio stream callback)
/// notifies the condvar after each write, ensuring low-latency wakeup.
///
/// ## EOF Detection
///
/// When the producer is dropped, `is_abandoned()` returns `true`, signaling
/// end-of-stream. The reader never relies on a notification to observe it:
/// each wait is bounded by [`READ_WAIT_BOUND`] and is followed by a re-check,
/// so a notification that lands before the producer is abandoned, or between
/// the reader's check and its wait, delays EOF by at most one bound.
pub struct RingBufferInput {
    /// The consumer end of the ring buffer for audio samples.
    consumer: rtrb::Consumer<f32>,

    /// Condvar for signaling when new samples are available.
    ///
    /// The producer (audio stream callback) calls `notify_one()` after writing
    /// samples. The consumer waits on this condvar when the ring buffer doesn't
    /// have enough samples available.
    notify: Arc<Condvar>,

    /// Mutex required for condvar wait protocol.
    ///
    /// This is a dummy mutex (contains no data) used solely to satisfy the
    /// condvar API requirements. The actual synchronization is handled by the
    /// lock-free ring buffer.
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
        // block until enough slots are available
        let target = dst.len();
        loop {
            let available = self.consumer.slots();
            if available >= target {
                break; // there are enough slots available
            } else if self.consumer.is_abandoned() {
                return Ok(0); // EOF
            }
            let guard = self.mutex.lock().unwrap();
            // Bounded so that a lost wake-up costs one poll (audio-1).
            drop(self.notify.wait_timeout(guard, READ_WAIT_BOUND).unwrap());
        }
        // read at most the number of samples that will fit in dst
        let chunk = self.consumer.read_chunk(target)?;
        // written will be <= dst.len()
        let written = chunk.len();
        // copy samples into dst, consuming chunk
        for (i, o) in chunk.into_iter().zip(dst) {
            *o = i;
        }
        Ok(written)
    }
}

/// Lock-free ring buffer audio output for native platforms.
///
/// Uses `rtrb::Producer` with the chunks API (`write_chunk_uninit()`) for
/// efficient bulk writes, eliminating per-sample overhead compared to
/// channel-based approaches.
///
/// ## Non-blocking Behavior
///
/// Unlike [`RingBufferInput`], this output is fully non-blocking and does not
/// use a `Condvar`. When the ring buffer is full, samples are simply dropped
/// rather than blocking the producer thread. This is the correct behavior for
/// audio output: it is better to drop samples than to block the processor
/// thread and cause cascading latency.
///
/// ## Chunk-based Writes
///
/// The `write_samples` implementation uses `write_chunk_uninit()` to acquire a
/// contiguous writable region, then fills it using `fill_from_iter()`. The chunk
/// is automatically committed when dropped, requiring only 1-2 atomic operations
/// regardless of sample count.
pub struct RingBufferOutput {
    /// The producer end of the ring buffer for audio samples.
    producer: rtrb::Producer<f32>,
}

impl RingBufferOutput {
    /// Creates a new `RingBufferOutput` wrapping the given producer.
    ///
    /// # Arguments
    ///
    /// * `producer` - The producer end of an `rtrb::RingBuffer<f32>`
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

#[cfg(test)]
#[cfg(not(target_family = "wasm"))]
mod tests {
    use super::*;
    use rtrb::RingBuffer;
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    #[test]
    fn ring_buffer_output_not_full_when_empty() {
        let (producer, _consumer) = RingBuffer::<f32>::new(480);
        let output = RingBufferOutput::new(producer);
        assert!(!output.is_full());
    }

    #[test]
    fn ring_buffer_output_is_full_when_saturated() {
        let (producer, _consumer) = RingBuffer::<f32>::new(480);
        let mut output = RingBufferOutput::new(producer);
        let samples = vec![1.0; 480];
        output.write_samples(&samples).unwrap();
        assert!(output.is_full());
    }

    #[test]
    fn ring_buffer_output_write_samples_returns_zero_loss_on_space() {
        let (producer, _consumer) = RingBuffer::<f32>::new(480);
        let mut output = RingBufferOutput::new(producer);
        let samples = vec![0.25; 480];

        let loss = output.write_samples(&samples).unwrap();
        assert_eq!(loss, 0);
    }

    #[test]
    fn ring_buffer_output_write_samples_drops_when_full() {
        let (producer, _consumer) = RingBuffer::<f32>::new(480);
        let mut output = RingBufferOutput::new(producer);
        let samples = vec![0.5; 480];
        output.write_samples(&samples).unwrap();

        let loss = output.write_samples(&samples).unwrap();
        assert_eq!(loss, samples.len());
    }

    #[test]
    fn ring_buffer_output_partial_write_when_partially_full() {
        let capacity = 10;
        let (producer, _consumer) = RingBuffer::<f32>::new(capacity);
        let mut output = RingBufferOutput::new(producer);
        output.write_samples(&[0.1; 5]).unwrap();

        let samples = vec![0.2; 8];
        let loss = output.write_samples(&samples).unwrap();
        assert_eq!(loss, 3);
    }

    #[test]
    fn ring_buffer_output_written_samples_readable_by_consumer() {
        let (producer, mut consumer) = RingBuffer::<f32>::new(8);
        let mut output = RingBufferOutput::new(producer);
        let samples = [0.1, 0.2, 0.3, 0.4];
        output.write_samples(&samples).unwrap();

        let chunk = consumer.read_chunk(samples.len()).unwrap();
        let actual: Vec<f32> = chunk.into_iter().collect();
        assert_eq!(actual, samples);
    }

    #[test]
    fn ring_buffer_input_reads_available_samples() {
        let (mut producer, consumer) = RingBuffer::<f32>::new(480);
        let notify = Arc::new(Condvar::new());
        let mut input = RingBufferInput::new(consumer, notify.clone());
        let expected: Vec<f32> = (0..480).map(|i| i as f32).collect();
        let chunk = producer.write_chunk_uninit(expected.len()).unwrap();
        chunk.fill_from_iter(expected.iter().copied());
        notify.notify_one();

        let handle = thread::spawn(move || {
            let mut dst = vec![0.0; 480];
            let read = input.read_into(&mut dst).unwrap();
            (read, dst)
        });

        let (read, actual) = handle.join().unwrap();
        assert_eq!(read, 480);
        assert_eq!(actual, expected);
    }

    #[test]
    fn ring_buffer_input_returns_zero_on_abandoned() {
        let (producer, consumer) = RingBuffer::<f32>::new(480);
        let notify = Arc::new(Condvar::new());
        let mut input = RingBufferInput::new(consumer, notify);
        drop(producer);

        let mut dst = vec![0.0; 480];
        let read = input.read_into(&mut dst).unwrap();
        assert_eq!(read, 0);
    }

    /// audio-1 (network race audit, 2026-12-18): a reader that re-parks after a
    /// wake-up delivered *before* its producer is abandoned is never woken
    /// again, although the producer is gone.
    ///
    /// `Drop for RingBufferSender` runs `notify_one()` in its body and only
    /// then drops the `producer` field, which is what sets `is_abandoned()`.
    /// A woken reader that re-checks in between sees no data and a live
    /// producer and parks again; nothing notifies it afterwards, so the input
    /// processor thread stays parked for the rest of the process. The test
    /// reproduces that interleaving with the gap widened: the reader is
    /// woken, settles back onto the condvar, and only then is the producer
    /// abandoned, exactly the order the drop produces.
    #[test]
    fn ring_buffer_input_reader_woken_before_abandon_still_reaches_eof() {
        let (producer, consumer) = RingBuffer::<f32>::new(480);
        let notify = Arc::new(Condvar::new());
        let mut input = RingBufferInput::new(consumer, notify.clone());

        let reader = thread::spawn(move || {
            let mut dst = vec![0.0; 480];
            input.read_into(&mut dst)
        });

        // The reader has no data and parks. Whether or not it is parked yet,
        // it is parked by the time the producer is abandoned below.
        thread::sleep(Duration::from_millis(100));
        // Step one of `Drop for RingBufferSender`: notify_one(). The woken
        // reader finds `slots() < 480` and `is_abandoned() == false` and parks.
        notify.notify_one();
        thread::sleep(Duration::from_millis(100));
        // Step two: the `producer` field is dropped. No notification follows.
        drop(producer);

        let deadline = Instant::now() + Duration::from_secs(3);
        while !reader.is_finished() {
            assert!(
                Instant::now() < deadline,
                "audio-1: the input reader must observe EOF once its producer is \
                 abandoned; expected read_into to return Ok(0) after the wake-up \
                 that precedes the abandon, observed the reader still parked 3 s \
                 later (lost wake-up: the drop notifies before abandoning)"
            );
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            reader
                .join()
                .unwrap()
                .expect("audio-1: read_into must end with EOF"),
            0
        );
    }

    /// audio-1, drop path: dropping the real input sender wakes a reader that
    /// is parked *without* a bound, and the producer is abandoned when it
    /// wakes. A drop that stopped notifying would leave this reader parked and
    /// make every teardown wait out `READ_WAIT_BOUND`. The order inside the
    /// drop (abandon, then notify) cannot be forced from outside; the
    /// bounded-wait test above covers a notification that arrives too early.
    #[test]
    fn dropping_the_input_sender_wakes_a_parked_reader_at_end_of_stream() {
        use crate::io::input::RingBufferSender;

        let (producer, consumer) = RingBuffer::<f32>::new(480);
        let notify = Arc::new(Condvar::new());
        let gate = Arc::new(Mutex::new(false));
        let mut sender = RingBufferSender::new(producer, notify.clone());

        // Prove the sender is live: a write reaches the consumer.
        sender.write(4, [0.5_f32; 4].into_iter());
        assert_eq!(consumer.slots(), 4);

        let (parked_tx, parked_rx) = std::sync::mpsc::channel();
        let reader_gate = gate.clone();
        let reader = thread::spawn(move || {
            let mut parked = reader_gate.lock().unwrap();
            parked_tx.send(()).unwrap();
            // Unbounded waits; `*parked` filters spurious wake-ups.
            while !*parked {
                parked = notify.wait(parked).unwrap();
            }
            consumer.is_abandoned()
        });

        parked_rx.recv().unwrap();
        // Once the gate is free again the reader is inside `wait`.
        {
            let mut flag = gate.lock().unwrap();
            *flag = true;
            // Dropped while holding the gate, so the notification cannot fire
            // before the reader is parked.
            drop(sender);
        }

        let deadline = Instant::now() + Duration::from_secs(3);
        while !reader.is_finished() {
            assert!(
                Instant::now() < deadline,
                "audio-1: dropping the input sender must wake a parked reader"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            reader.join().unwrap(),
            "audio-1: the reader woken by the sender's drop must see the producer abandoned"
        );
    }
}
