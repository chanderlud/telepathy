//! What reaches the speaker: decoded, scaled and resampled frames, and none while deafened.

use super::{assert_i16_content_close, flatten_recorded, make_output_state};
use crate::doubles::{
    QueueSource, RecordingAudioOutput, SineSource, TEST_SAMPLE_RATE, TestAudioOutput,
    raw_frame_from_i16, raw_frame_with_start,
};
use atomic_float::AtomicF32;
use bytes::{Bytes, BytesMut};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use telepathy_audio::FRAME_SIZE;
use telepathy_audio::adapters::MpscSource;
use telepathy_audio::io::{AudioDataSource, ClosedOrFailed};
use telepathy_audio::processor::{DecodeFrames, OutputProcessorState, process_output};
use telepathy_audio::sea::codec::file::SeaFileHeader;
use telepathy_audio::sea::decoder::SeaDecoder;
use telepathy_audio::sea::encoder::{EncoderSettings, SeaEncoder};

const TEST_FRAMES: usize = 100;

/// Changes the volume while the stream runs.
struct VolumeSource {
    volume: Arc<AtomicF32>,
    levels: std::sync::Mutex<VecDeque<f32>>,
}

impl AudioDataSource for VolumeSource {
    fn recv(&self) -> Result<Bytes, ClosedOrFailed> {
        let level = self.levels.lock().unwrap().pop_front();
        self.volume
            .store(level.ok_or(ClosedOrFailed::Closed)?, Ordering::Relaxed);
        Ok(raw_frame_from_i16(&[8_192; FRAME_SIZE]))
    }
}

#[test]
fn output_processor_decodes_frames_with_sea() {
    let mut encoder =
        SeaEncoder::new(1, TEST_SAMPLE_RATE as u32, EncoderSettings::default()).unwrap();
    let mut encoded_frames = Vec::new();
    let mut original_frames = Vec::new();
    let mut phase = 0.0_f64;

    for _ in 0..10 {
        let frame = std::array::from_fn(|_| {
            let sample = (phase.sin() * 16_000.0) as i16;
            phase += 2.0 * std::f64::consts::PI * 440.0 / TEST_SAMPLE_RATE as f64;
            sample
        });
        original_frames.extend_from_slice(&frame);
        let mut encoded = BytesMut::new();
        encoder.encode_frame(frame, &mut encoded).unwrap();
        encoded_frames.push(encoded.freeze());
    }

    let header = SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: encoder.chunk_size(),
        frames_per_chunk: FRAME_SIZE as u16,
        sample_rate: TEST_SAMPLE_RATE as u32,
    };
    let decoder = SeaDecoder::new(header).unwrap();
    let source = QueueSource::new(encoded_frames);
    let (output, recorded) = RecordingAudioOutput::new();

    process_output(
        &source,
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        OutputProcessorState::default(),
        DecodeFrames::sea(decoder),
    )
    .unwrap();

    let samples = flatten_recorded(&recorded);
    assert_eq!(samples.len(), FRAME_SIZE * 10);
    assert_i16_content_close(&samples, &original_frames, 500);
}

#[test]
fn output_processor_applies_each_volume_change_to_the_next_frame() {
    let levels = [1.0, 0.5, 2.0, 0.0, 100.0];
    let volume = Arc::new(AtomicF32::new(0.0));
    let source = VolumeSource {
        volume: volume.clone(),
        levels: std::sync::Mutex::new(levels.into()),
    };
    let rms = Arc::new(AtomicF32::new(0.0));
    let state = make_output_state(
        &volume,
        rms.clone(),
        &Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
    );
    let (output, recorded) = RecordingAudioOutput::new();

    process_output(
        &source,
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        state,
        DecodeFrames::default(),
    )
    .unwrap();

    for (frame, level) in recorded.lock().unwrap().iter().zip(levels) {
        let expected = (0.25 * level).min(1.0);
        assert!(
            frame.iter().all(|sample| (sample - expected).abs() < 1e-4),
            "{} at volume {level}",
            frame[0]
        );
    }
    assert_eq!(recorded.lock().unwrap().len(), levels.len());
    assert_eq!(rms.load(Ordering::Relaxed), 1.0);
}

#[test]
fn output_processor_raw_frame_writes_exact_sample_values() {
    let input_samples = [i16::MIN, -12_000, 0, 12_000, i16::MAX];
    let mut frame_samples = vec![0_i16; FRAME_SIZE];
    frame_samples[..input_samples.len()].copy_from_slice(&input_samples);
    let source = QueueSource::new(vec![raw_frame_from_i16(&frame_samples)]);
    let (output, recorded) = RecordingAudioOutput::new();

    process_output(
        &source,
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        OutputProcessorState::default(),
        DecodeFrames::default(),
    )
    .unwrap();

    let samples = flatten_recorded(&recorded);
    assert_i16_content_close(&samples[..input_samples.len()], &input_samples, 1);
    assert_eq!(samples.len(), FRAME_SIZE);
}

#[test]
fn output_processor_resampling_delivers_all_frames() {
    let input_frames = TEST_FRAMES;
    let source = SineSource::new(input_frames, TEST_SAMPLE_RATE, 440.0, 0.7);
    let (output, recorded) = RecordingAudioOutput::new();
    let state = OutputProcessorState::default();

    let input_rate = TEST_SAMPLE_RATE;
    let output_rate = 44_100;

    process_output(
        &source,
        output,
        input_rate,
        output_rate,
        state,
        DecodeFrames::default(),
    )
    .unwrap();

    let samples = flatten_recorded(&recorded);
    let expected_samples = TEST_FRAMES * FRAME_SIZE * output_rate / input_rate;
    assert!(
        samples.len().abs_diff(expected_samples) <= TEST_FRAMES,
        "expected approximately {expected_samples} resampled samples, got {}",
        samples.len()
    );
    let peak = samples.iter().fold(0.0_f32, |acc, s| acc.max(s.abs()));
    let expected_peak = 0.7_f32;
    assert!((peak - expected_peak).abs() <= expected_peak * 0.05);

    let mut crossing_positions = Vec::new();
    for (idx, pair) in samples.windows(2).enumerate() {
        if pair[0] <= 0.0 && pair[1] > 0.0 {
            crossing_positions.push(idx);
        }
    }
    assert!(crossing_positions.len() > 3);
    assert!(crossing_positions.windows(2).all(|w| w[1] > w[0]));
}

#[test]
fn output_processor_resampling_48k_to_96k() {
    let frames: Vec<Bytes> = (0..20)
        .map(|idx| raw_frame_with_start((idx as i16) * 20))
        .collect();
    let source = QueueSource::new(frames);
    let (output, recorded) = RecordingAudioOutput::new();

    process_output(
        &source,
        output,
        48_000,
        96_000,
        OutputProcessorState::default(),
        DecodeFrames::default(),
    )
    .unwrap();

    let samples = flatten_recorded(&recorded);
    assert!(samples.windows(2).any(|pair| pair[1] > pair[0]));
}

#[test]
fn output_processor_resampling_48k_to_8k() {
    let frames: Vec<Bytes> = (0..20)
        .map(|idx| raw_frame_with_start((idx as i16) * 20))
        .collect();
    let source = QueueSource::new(frames);
    let (output, recorded) = RecordingAudioOutput::new();

    process_output(
        &source,
        output,
        48_000,
        8_000,
        OutputProcessorState::default(),
        DecodeFrames::default(),
    )
    .unwrap();

    let samples = flatten_recorded(&recorded);
    assert!(samples.windows(2).any(|pair| pair[1] > pair[0]));
}

#[test]
fn output_processor_deafened_writes_no_samples() {
    let (input_tx, input_rx) = mpsc::channel::<Bytes>();
    let (output, samples_counter, _frames_counter) = TestAudioOutput::new();

    let deafened = Arc::new(AtomicBool::new(true));
    let output_volume = Arc::new(AtomicF32::new(1.0));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let loss_sender = Arc::new(AtomicUsize::new(0));
    let state = make_output_state(&output_volume, rms_sender, &deafened, loss_sender);

    for _ in 0..10 {
        let mut frame = BytesMut::with_capacity(FRAME_SIZE * 2);
        frame.resize(FRAME_SIZE * 2, 0);
        input_tx.send(frame.freeze()).expect("Failed to send frame");
    }
    drop(input_tx);

    let handle = thread::spawn(move || {
        process_output(
            &MpscSource::new(input_rx),
            output,
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            state,
            DecodeFrames::default(),
        )
    });

    handle
        .join()
        .expect("Output processor panicked")
        .expect("Output processor failed");

    assert_eq!(
        samples_counter.load(Ordering::Relaxed),
        0,
        "deafened output processor must not write any samples"
    );
}
