//! The volume, the reported level and the threshold below which audio counts as silence.

use super::make_input_state;
use crate::doubles::{PatternAudioInput, TEST_SAMPLE_RATE, TestAudioInput};
use atomic_float::AtomicF32;
use bytes::Bytes;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;
use telepathy_audio::FRAME_SIZE;
use telepathy_audio::adapters::MpscSink;
use telepathy_audio::processor::{
    InputEffects, MINIMUM_SILENCE_LENGTH as PRODUCTION_MINIMUM_SILENCE_LENGTH, process_input,
};

const MINIMUM_SILENCE_LENGTH: usize = PRODUCTION_MINIMUM_SILENCE_LENGTH as usize;

fn run_input_and_measure_rms(input_volume: f32) -> f32 {
    let input = TestAudioInput::new(FRAME_SIZE * 20);
    let (tx, rx) = mpsc::channel::<Bytes>();

    let muted = Arc::new(AtomicBool::new(false));
    let input_volume = Arc::new(AtomicF32::new(input_volume));
    let rms_threshold = Arc::new(AtomicF32::new(0.0));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let state = make_input_state(&input_volume, &rms_threshold, &muted, rms_sender);

    let handle = thread::spawn(move || {
        process_input(
            input,
            &MpscSink::new(tx),
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            state,
            InputEffects::default(),
        )
    });

    let mut sum_sq = 0.0_f64;
    let mut count = 0_usize;
    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(frame) => {
                for chunk in frame.as_ref().chunks_exact(2) {
                    let sample = i16::from_ne_bytes([chunk[0], chunk[1]]);
                    let sample = f64::from(sample);
                    sum_sq += sample * sample;
                    count += 1;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
        }
    }

    handle.join().unwrap().unwrap();
    assert!(count > 0);
    (sum_sq / count as f64).sqrt() as f32
}

fn rms_i16_from_bytes(frame: &[u8]) -> f32 {
    let mut sum_sq = 0.0_f64;
    let mut count = 0_usize;
    for chunk in frame.chunks_exact(2) {
        let sample = i16::from_ne_bytes([chunk[0], chunk[1]]) as f64;
        sum_sq += sample * sample;
        count += 1;
    }
    ((sum_sq / count as f64).sqrt()) as f32
}

#[test]
fn input_processor_volume_halved_halves_rms() {
    let rms_a = run_input_and_measure_rms(1.0);
    let rms_b = run_input_and_measure_rms(0.5);

    assert!(rms_a > 1.0, "expected non-zero baseline RMS, got {rms_a}");
    let ratio = rms_b / rms_a;
    assert!(
        (0.45..=0.55).contains(&ratio),
        "expected ratio near 0.5, got {ratio}"
    );
}

#[test]
fn input_processor_volume_zero_yields_silence() {
    let input = TestAudioInput::new(FRAME_SIZE * 12);
    let (tx, rx) = mpsc::channel::<Bytes>();
    let state = make_input_state(
        &Arc::new(AtomicF32::new(0.0)),
        &Arc::new(AtomicF32::new(0.0)),
        &Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicF32::new(0.0)),
    );

    let handle = thread::spawn(move || {
        process_input(
            input,
            &MpscSink::new(tx),
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            state,
            InputEffects::default(),
        )
    });

    while let Ok(frame) = rx.recv_timeout(Duration::from_millis(200)) {
        assert!(rms_i16_from_bytes(frame.as_ref()) < 1.0);
    }
    handle.join().unwrap().unwrap();
}

#[test]
fn input_processor_updates_rms_atomic() {
    let input = TestAudioInput::new(FRAME_SIZE * 5);
    let (tx, rx) = mpsc::channel::<Bytes>();

    let muted = Arc::new(AtomicBool::new(false));
    let input_volume = Arc::new(AtomicF32::new(1.0));
    let rms_threshold = Arc::new(AtomicF32::new(0.0));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let state = make_input_state(&input_volume, &rms_threshold, &muted, rms_sender.clone());

    let handle = thread::spawn(move || {
        process_input(
            input,
            &MpscSink::new(tx),
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            state,
            InputEffects::default(),
        )
    });

    while rx.recv_timeout(Duration::from_millis(200)).is_ok() {}
    handle.join().unwrap().unwrap();

    let rms = rms_sender.load(Ordering::Relaxed);
    assert!(
        (10_000.0..13_500.0).contains(&rms),
        "expected half-amplitude sine RMS in i16 units, got {rms}"
    );
}

#[test]
fn input_processor_drops_frames_after_silence_threshold() {
    let total_samples = FRAME_SIZE * (MINIMUM_SILENCE_LENGTH + 10);
    let input = TestAudioInput::new(total_samples);
    let (tx, rx) = mpsc::channel::<Bytes>();

    let muted = Arc::new(AtomicBool::new(false));
    let input_volume = Arc::new(AtomicF32::new(1.0));
    let rms_threshold = Arc::new(AtomicF32::new(f32::MAX));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let state = make_input_state(&input_volume, &rms_threshold, &muted, rms_sender);

    let handle = thread::spawn(move || {
        process_input(
            input,
            &MpscSink::new(tx),
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            state,
            InputEffects::default(),
        )
    });

    for _ in 0..MINIMUM_SILENCE_LENGTH {
        rx.recv_timeout(Duration::from_millis(200))
            .expect("expected frame before silence suppression threshold");
    }

    if rx.recv_timeout(Duration::from_millis(200)).is_ok() {
        panic!("received frame after silence suppression threshold");
    }

    handle.join().unwrap().unwrap();
    assert!(rx.try_recv().is_err());
}

#[test]
fn input_processor_resumes_after_silence_when_signal_returns() {
    let silent_frames = MINIMUM_SILENCE_LENGTH + 10;
    let signal_frames = 8;
    let mut samples = vec![0.0_f32; silent_frames * FRAME_SIZE];
    let mut phase = 0.0_f64;
    for _ in 0..(signal_frames * FRAME_SIZE) {
        samples.push((phase.sin() as f32) * 0.8);
        phase += 2.0 * std::f64::consts::PI * 440.0 / TEST_SAMPLE_RATE as f64;
    }

    let input = PatternAudioInput::new(samples);
    let (tx, rx) = mpsc::channel::<Bytes>();

    let muted = Arc::new(AtomicBool::new(false));
    let input_volume = Arc::new(AtomicF32::new(1.0));
    let rms_threshold = Arc::new(AtomicF32::new(1.0));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let state = make_input_state(&input_volume, &rms_threshold, &muted, rms_sender.clone());

    let handle = thread::spawn(move || {
        process_input(
            input,
            &MpscSink::new(tx),
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            state,
            InputEffects::default(),
        )
    });

    let mut frames = Vec::new();
    while let Ok(frame) = rx.recv_timeout(Duration::from_millis(200)) {
        frames.push(frame);
    }
    handle.join().unwrap().unwrap();

    assert!(frames.len() >= MINIMUM_SILENCE_LENGTH + signal_frames);
    for frame in frames.iter().take(MINIMUM_SILENCE_LENGTH) {
        assert!(rms_i16_from_bytes(frame.as_ref()) < 1.0);
    }
    let non_silent = frames
        .iter()
        .skip(MINIMUM_SILENCE_LENGTH)
        .filter(|frame| rms_i16_from_bytes(frame.as_ref()) > 1.0)
        .count();
    assert!(non_silent >= signal_frames);
    assert!(rms_sender.load(Ordering::Relaxed) > 1.0);
}

#[test]
fn input_processor_boundary_silence_length_equals_threshold() {
    let signal_frames = 6;
    let mut samples = vec![0.0_f32; MINIMUM_SILENCE_LENGTH * FRAME_SIZE];
    let mut phase = 0.0_f64;
    for _ in 0..(signal_frames * FRAME_SIZE) {
        samples.push((phase.sin() as f32) * 0.8);
        phase += 2.0 * std::f64::consts::PI * 440.0 / TEST_SAMPLE_RATE as f64;
    }

    let input = PatternAudioInput::new(samples);
    let (tx, rx) = mpsc::channel::<Bytes>();
    let state = make_input_state(
        &Arc::new(AtomicF32::new(1.0)),
        &Arc::new(AtomicF32::new(1.0)),
        &Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicF32::new(0.0)),
    );

    let handle = thread::spawn(move || {
        process_input(
            input,
            &MpscSink::new(tx),
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            state,
            InputEffects::default(),
        )
    });

    let mut frames = Vec::new();
    while let Ok(frame) = rx.recv_timeout(Duration::from_millis(200)) {
        frames.push(frame);
    }
    handle.join().unwrap().unwrap();

    assert!(frames.len() >= MINIMUM_SILENCE_LENGTH + signal_frames);
    assert!(
        frames
            .iter()
            .take(MINIMUM_SILENCE_LENGTH)
            .all(|frame| rms_i16_from_bytes(frame.as_ref()) < 1.0)
    );
    assert!(
        frames
            .iter()
            .skip(MINIMUM_SILENCE_LENGTH)
            .take(signal_frames)
            .all(|frame| rms_i16_from_bytes(frame.as_ref()) > 1.0)
    );
}
