use super::{PROCESSOR_DEADLINE, make_input_state, run_input_processor};
use crate::doubles::{TEST_SAMPLE_RATE, TestAudioInput, bytes_to_i16_samples};
use atomic_float::AtomicF32;
use bytes::Bytes;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;
use telepathy_audio::adapters::MpscSink;
use telepathy_audio::io::AudioDataSink;
use telepathy_audio::io::ClosedOrFailed;
use telepathy_audio::processor::{AudioInput, InputEffects, process_input};
use telepathy_audio::{Error, FRAME_SIZE};

/// A microphone that is loud until the user unmutes and silent afterwards, so
/// any loud sample sent after the unmute was captured before it.
struct MutedMicrophone {
    muted: Arc<AtomicBool>,
    /// Reads served while muted before the user unmutes.
    muted_reads_left: usize,
    /// Reads served after the unmute. With none, the stream ends while muted.
    reads_after_unmute: usize,
    unmuted_again: bool,
}

impl AudioInput for MutedMicrophone {
    fn read_into(&mut self, dst: &mut [f32]) -> Result<usize, Error> {
        if self.muted.load(Ordering::Relaxed) {
            if self.muted_reads_left > 0 {
                self.muted_reads_left -= 1;
            } else if self.reads_after_unmute > 0 {
                self.muted.store(false, Ordering::Relaxed);
                self.unmuted_again = true;
            } else {
                return Ok(0);
            }
        }
        if self.unmuted_again {
            if self.reads_after_unmute == 0 {
                return Ok(0);
            }
            self.reads_after_unmute -= 1;
        }
        dst.fill(if self.unmuted_again { 0.0 } else { 0.8 });
        Ok(dst.len())
    }
}

/// Mutes the stream while it delivers one chosen frame, so the mute lands
/// directly before the resampler's next request.
struct MutingSink {
    muted: Arc<AtomicBool>,
    mute_at_frame: usize,
    frames: Arc<std::sync::Mutex<Vec<Vec<i16>>>>,
}

impl AudioDataSink for MutingSink {
    fn send(&self, data: Bytes) -> Result<(), ClosedOrFailed> {
        assert!(
            !self.muted.load(Ordering::Relaxed),
            "no frame is sent while the stream is muted"
        );
        let mut frames = self.frames.lock().unwrap();
        frames.push(bytes_to_i16_samples(data.as_ref()));
        if frames.len() == self.mute_at_frame {
            self.muted.store(true, Ordering::Relaxed);
        }
        Ok(())
    }
}

#[test]
fn input_processor_muted_sends_no_frames() {
    let total_samples = FRAME_SIZE * 50;
    let input = TestAudioInput::new(total_samples);

    let (output_tx, output_rx) = mpsc::channel::<Bytes>();

    let muted = Arc::new(AtomicBool::new(true));
    let input_volume = Arc::new(AtomicF32::new(1.0));
    let rms_threshold = Arc::new(AtomicF32::new(1.0));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let state = make_input_state(&input_volume, &rms_threshold, &muted, rms_sender.clone());

    let handle = thread::spawn(move || {
        process_input(
            input,
            &MpscSink::new(output_tx),
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            state,
            InputEffects::default(),
        )
    });

    let mut frames_received = 0;
    loop {
        match output_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(_) => frames_received += 1,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                panic!("Input processor did not terminate after consuming all input");
            }
        }
    }

    handle
        .join()
        .expect("Input processor panicked")
        .expect("Input processor failed");

    assert_eq!(
        frames_received, 0,
        "muted input processor must not emit frames"
    );
    assert_eq!(rms_sender.load(Ordering::Relaxed), 0.0);
}

#[test]
fn input_processor_unmute_resumes_emission() {
    struct ControlledInput {
        reads: mpsc::Sender<()>,
        frames: mpsc::Receiver<f32>,
    }

    impl AudioInput for ControlledInput {
        fn read_into(&mut self, dst: &mut [f32]) -> Result<usize, Error> {
            self.reads.send(()).unwrap();
            let Ok(sample) = self.frames.recv() else {
                return Ok(0);
            };
            dst.fill(sample);
            Ok(dst.len())
        }
    }

    let (read_tx, read_rx) = mpsc::channel();
    let (frame_tx, frame_rx) = mpsc::channel();
    let input = ControlledInput {
        reads: read_tx,
        frames: frame_rx,
    };
    let (output_tx, output_rx) = mpsc::channel::<Bytes>();

    let muted = Arc::new(AtomicBool::new(true));
    let input_volume = Arc::new(AtomicF32::new(1.0));
    let rms_threshold = Arc::new(AtomicF32::new(0.0));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let state = make_input_state(&input_volume, &rms_threshold, &muted, rms_sender);

    let handle = thread::spawn(move || {
        process_input(
            input,
            &MpscSink::new(output_tx),
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            state,
            InputEffects::default(),
        )
    });

    read_rx
        .recv_timeout(PROCESSOR_DEADLINE)
        .expect("the processor requests its first frame");
    frame_tx.send(-0.25).unwrap();
    read_rx
        .recv_timeout(PROCESSOR_DEADLINE)
        .expect("the processor consumed the frame while muted");
    assert!(
        matches!(output_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
        "the processor must stay open without emitting the muted frame"
    );

    muted.store(false, Ordering::Relaxed);
    frame_tx.send(0.25).unwrap();
    drop(frame_tx);
    let frame = output_rx
        .recv_timeout(PROCESSOR_DEADLINE)
        .expect("expected frame after unmute");
    let decoded = bytes_to_i16_samples(frame.as_ref());
    let expected = (0.25 * i16::MAX as f32).round() as i16;
    assert_eq!(decoded.len(), FRAME_SIZE);
    assert!(
        decoded
            .iter()
            .all(|sample| (*sample - expected).unsigned_abs() <= 1)
    );

    handle.join().unwrap().unwrap();
}

/// Mutes a 22.05 kHz stream after each of its first eight frames in turn, so that
/// one mute lands right before a request for no input. Returns the frames sent
/// after each unmute.
fn mute_at_each_frame(reads_after_unmute: usize) -> Vec<Vec<Vec<i16>>> {
    (1..=8)
        .map(|mute_at_frame| {
            let muted = Arc::new(AtomicBool::new(false));
            let frames = Arc::new(std::sync::Mutex::new(Vec::new()));
            run_input_processor(
                MutedMicrophone {
                    muted: muted.clone(),
                    muted_reads_left: 50,
                    reads_after_unmute,
                    unmuted_again: false,
                },
                MutingSink {
                    muted: muted.clone(),
                    mute_at_frame,
                    frames: frames.clone(),
                },
                22_050,
                48_000,
                None,
                make_input_state(
                    &Arc::new(AtomicF32::new(1.0)),
                    &Arc::new(AtomicF32::new(0.0)),
                    &muted,
                    Arc::default(),
                ),
            );
            let sent = frames.lock().unwrap().clone();
            assert!(sent.len() >= mute_at_frame, "the mute was reached");
            sent[mute_at_frame..].to_vec()
        })
        .collect()
}

#[test]
fn input_processor_reads_on_while_muted_and_sends_nothing_captured_before_the_unmute() {
    for (index, after_unmute) in mute_at_each_frame(60).into_iter().enumerate() {
        assert!(
            after_unmute.len() > 50,
            "audio resumes after a mute at frame {}, got {} frames",
            index + 1,
            after_unmute.len()
        );
        assert!(
            after_unmute.iter().flatten().all(|&sample| sample == 0),
            "audio captured before the unmute was sent after a mute at frame {}",
            index + 1
        );
    }
}

#[test]
fn input_processor_ends_when_the_stream_ends_while_muted() {
    for after_mute in mute_at_each_frame(0) {
        assert!(after_mute.is_empty());
    }
}
