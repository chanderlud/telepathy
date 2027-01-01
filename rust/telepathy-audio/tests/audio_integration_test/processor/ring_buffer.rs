use rtrb::RingBuffer;
use std::sync::{Arc, Condvar};
use std::thread;
use std::time::{Duration, Instant};
use telepathy_audio::processor::{AudioInput, AudioOutput, RingBufferInput, RingBufferOutput};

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
