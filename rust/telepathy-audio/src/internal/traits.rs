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

pub trait AudioInput {
    /// Writes the samples that are available to `dst` and returns how many. It blocks
    /// until there is at least one, so zero means the end of the stream.
    fn read_into(&mut self, dst: &mut [f32]) -> Result<usize, Error>;
}

pub trait AudioOutput {
    /// Returns true if pushing more audio would overflow / backlog too much.
    fn is_full(&self) -> bool;

    /// Writes as many samples as it can and returns how many it dropped.
    fn write_samples(&mut self, samples: &[f32]) -> Result<usize, Error>;
}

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
mod tests {
    use super::*;
    use rtrb::RingBuffer;
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    #[test]
    fn a_ring_holds_200_ms_and_never_less_than_at_48_khz() {
        for (rate, frames) in [
            (8_000, 9_600),
            (48_000, 9_600),
            (96_000, 19_200),
            (384_000, 76_800),
        ] {
            assert_eq!(ring_frames(rate), frames, "{rate} Hz");
        }
    }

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

    #[test]
    fn a_reader_gets_what_has_arrived_before_the_stream_ends() {
        let (mut producer, consumer) = RingBuffer::<f32>::new(480);
        let mut input = RingBufferInput::new(consumer, Arc::new(Condvar::new()));
        let written: Vec<f32> = (0..100).map(|sample| sample as f32).collect();
        let chunk = producer.write_chunk_uninit(written.len()).unwrap();
        chunk.fill_from_iter(written.iter().copied());
        drop(producer);

        let mut samples = [0.0; 480];
        assert_eq!(input.read_into(&mut samples).unwrap(), 100);
        assert_eq!(samples[..100], written);
        assert_eq!(input.read_into(&mut samples).unwrap(), 0);
    }

    #[test]
    fn a_chunk_that_does_not_fit_loses_only_its_end() {
        use crate::io::input::RingBufferSender;

        let (producer, mut consumer) = RingBuffer::<f32>::new(100);
        let mut sender = RingBufferSender::new(producer, Arc::new(Condvar::new()));
        sender.write(150, (0..150).map(|sample| sample as f32));

        assert_eq!(consumer.slots(), 100);
        let kept: Vec<f32> = consumer.read_chunk(100).unwrap().into_iter().collect();
        let expected: Vec<f32> = (0..100).map(|sample| sample as f32).collect();
        assert_eq!(kept, expected);
    }

    /// Widens the gap between the wake-up and the abandon that audio-1 in
    /// docs/findings/2026-12-18-network-race-audit/audio.md describes.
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
        // The woken reader finds no samples and a live producer, and parks again.
        notify.notify_one();
        thread::sleep(Duration::from_millis(100));
        // No notification follows.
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

    /// The reader parks without a bound, so it stays parked if the drop does not
    /// notify.
    #[test]
    fn dropping_the_input_sender_wakes_a_parked_reader_at_end_of_stream() {
        use crate::io::input::RingBufferSender;

        let (producer, consumer) = RingBuffer::<f32>::new(480);
        let notify = Arc::new(Condvar::new());
        let gate = Arc::new(Mutex::new(false));
        let mut sender = RingBufferSender::new(producer, notify.clone());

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
