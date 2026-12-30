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
fn a_chunk_that_does_not_fit_loses_only_its_end() {
    let (producer, mut consumer) = RingBuffer::<f32>::new(100);
    let mut sender = RingBufferSender::new(producer, Arc::new(Condvar::new()));
    sender.write(150, (0..150).map(|sample| sample as f32));

    assert_eq!(consumer.slots(), 100);
    let kept: Vec<f32> = consumer.read_chunk(100).unwrap().into_iter().collect();
    let expected: Vec<f32> = (0..100).map(|sample| sample as f32).collect();
    assert_eq!(kept, expected);
}

/// The reader parks without a bound, so it stays parked if the drop does not
/// notify.
#[test]
fn dropping_the_input_sender_wakes_a_parked_reader_at_end_of_stream() {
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
