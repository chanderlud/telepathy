//! Frames that never reach the speaker, and the loss they count as.

use super::{assert_i16_content_close, flatten_recorded, make_output_state};
use crate::doubles::{
    FailingAudioOutput, FailingSource, FullAudioOutput, PartialWriteOutput, PartiallyFullOutput,
    QueueSource, RecordingAudioOutput, RecordingFullOutput, TEST_SAMPLE_RATE, raw_frame_from_i16,
    raw_frame_with_start,
};
use atomic_float::AtomicF32;
use bytes::{Bytes, BytesMut};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use telepathy_audio::FRAME_SIZE;
use telepathy_audio::processor::{DecodeFrames, OutputProcessorState, process_output};
use telepathy_audio::sea::codec::file::SeaFileHeader;
use telepathy_audio::sea::decoder::SeaDecoder;
use telepathy_audio::sea::encoder::{EncoderSettings, SeaEncoder};

/// Plays `frames` and returns what reached the device and the samples lost.
fn play_and_count_loss(frames: Vec<Bytes>, decoder: Option<SeaDecoder>) -> (Vec<f32>, usize) {
    let loss = Arc::new(AtomicUsize::new(0));
    let state = make_output_state(
        &Arc::new(AtomicF32::new(1.0)),
        Arc::new(AtomicF32::new(0.0)),
        &Arc::new(AtomicBool::new(false)),
        loss.clone(),
    );
    let (output, recorded) = RecordingAudioOutput::new();

    process_output(
        &QueueSource::new(frames),
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        state,
        decoder.map_or_else(DecodeFrames::default, DecodeFrames::sea),
    )
    .expect("a malformed frame must not end the output processor");

    (flatten_recorded(&recorded), loss.load(Ordering::Relaxed))
}

#[test]
fn output_processor_counts_malformed_sea_frame_as_loss_and_continues() {
    let mut encoder =
        SeaEncoder::new(1, TEST_SAMPLE_RATE as u32, EncoderSettings::default()).unwrap();
    let originals: [[i16; FRAME_SIZE]; 2] = std::array::from_fn(|frame| {
        std::array::from_fn(|index| {
            let time = (frame * FRAME_SIZE + index) as f64 / TEST_SAMPLE_RATE as f64;
            ((2.0 * std::f64::consts::PI * 440.0 * time).sin() * 16_000.0) as i16
        })
    });
    let [first, second] = originals.map(|samples| {
        let mut encoded = BytesMut::new();
        encoder.encode_frame(samples, &mut encoded).unwrap();
        encoded.freeze()
    });
    let truncated = first.slice(..first.len() / 2);
    let garbage = Bytes::from_static(&[1, 2, 3, 4, 5]);

    for malformed in [Bytes::new(), garbage, truncated] {
        let decoder = SeaDecoder::new(SeaFileHeader {
            version: 1,
            channels: 1,
            chunk_size: encoder.chunk_size(),
            frames_per_chunk: FRAME_SIZE as u16,
            sample_rate: TEST_SAMPLE_RATE as u32,
        })
        .unwrap();
        let frames = vec![first.clone(), malformed, second.clone()];

        let (played, lost) = play_and_count_loss(frames, Some(decoder));

        assert_i16_content_close(&played, &originals.concat(), 500);
        assert_eq!(lost, FRAME_SIZE);
    }
}

#[test]
fn output_processor_counts_malformed_raw_frame_as_loss_and_continues() {
    let first = [1_000_i16; FRAME_SIZE];
    let second = [-2_000_i16; FRAME_SIZE];
    let frames = vec![
        raw_frame_from_i16(&first),
        raw_frame_from_i16(&first[1..]),
        raw_frame_from_i16(&second),
    ];

    let (played, lost) = play_and_count_loss(frames, None);

    assert_i16_content_close(&played, &[first, second].concat(), 0);
    assert_eq!(lost, FRAME_SIZE);
}

#[test]
fn output_processor_ignores_malformed_raw_frame() {
    let source = QueueSource::new(vec![Bytes::from_static(&[1, 2, 3])]);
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

    assert!(recorded.lock().unwrap().is_empty());
}

#[test]
fn output_processor_source_failures_propagate() {
    let (output, _recorded) = RecordingAudioOutput::new();

    let err = process_output(
        &FailingSource,
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        OutputProcessorState::default(),
        DecodeFrames::default(),
    )
    .unwrap_err();

    assert!(matches!(
        err,
        telepathy_audio::Error::Channel(telepathy_audio::ChannelError::DataSourceFailed(io))
            if io.to_string().contains("intentional source failure")
    ));
}

#[test]
fn output_processor_sink_failures_propagate() {
    let source = QueueSource::new(vec![raw_frame_with_start(0)]);

    let err = process_output(
        &source,
        FailingAudioOutput,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        OutputProcessorState::default(),
        DecodeFrames::default(),
    )
    .unwrap_err();

    assert!(matches!(
        err,
        telepathy_audio::Error::Channel(telepathy_audio::ChannelError::DataSinkFailed(io))
            if io.to_string().contains("intentional output failure")
    ));
}

#[test]
fn output_processor_counts_dropped_samples_when_full() {
    let mut frames = Vec::new();
    for _ in 0..10 {
        frames.push(Bytes::from(vec![0u8; FRAME_SIZE * 2]));
    }

    let source = QueueSource::new(frames);
    let output = FullAudioOutput;

    let output_volume = Arc::new(AtomicF32::new(1.0));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let deafened = Arc::new(AtomicBool::new(false));
    let loss_sender = Arc::new(AtomicUsize::new(0));
    let state = make_output_state(&output_volume, rms_sender, &deafened, loss_sender.clone());

    process_output(
        &source,
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        state,
        DecodeFrames::default(),
    )
    .unwrap();

    assert_eq!(loss_sender.load(Ordering::Relaxed), FRAME_SIZE * 10);
}

#[test]
fn output_processor_skips_write_samples_when_always_full() {
    let source = QueueSource::new(
        (0..3)
            .map(|_| Bytes::from(vec![0u8; FRAME_SIZE * 2]))
            .collect(),
    );
    let (output, recorded) = RecordingFullOutput::new();

    process_output(
        &source,
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        OutputProcessorState::default(),
        DecodeFrames::default(),
    )
    .unwrap();

    assert!(recorded.lock().unwrap().is_empty());
}

#[test]
fn output_processor_partial_full_window_counts_only_dropped() {
    let frame_count = 10;
    let fullness_schedule: VecDeque<bool> = (0..frame_count).map(|idx| idx % 2 == 0).collect();
    let expected_dropped = fullness_schedule.iter().filter(|&&full| full).count();

    let mut frames = Vec::new();
    for _ in 0..frame_count {
        frames.push(Bytes::from(vec![0u8; FRAME_SIZE * 2]));
    }
    let source = QueueSource::new(frames);
    let (output, dropped_frames, written_frames, _recorded) =
        PartiallyFullOutput::new(fullness_schedule);

    let output_volume = Arc::new(AtomicF32::new(1.0));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let deafened = Arc::new(AtomicBool::new(false));
    let loss_sender = Arc::new(AtomicUsize::new(0));
    let state = make_output_state(&output_volume, rms_sender, &deafened, loss_sender.clone());

    process_output(
        &source,
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        state,
        DecodeFrames::default(),
    )
    .unwrap();

    assert_eq!(dropped_frames.load(Ordering::Relaxed), expected_dropped);
    assert_eq!(
        written_frames.load(Ordering::Relaxed),
        frame_count - expected_dropped
    );
    assert_eq!(
        loss_sender.load(Ordering::Relaxed),
        FRAME_SIZE * expected_dropped
    );
}

#[test]
fn output_processor_records_partial_write_loss() {
    let frames: Vec<Bytes> = (0..7).map(|_| raw_frame_with_start(32)).collect();
    let source = QueueSource::new(frames);
    let (output, writes, recorded) = PartialWriteOutput::new(11);

    let output_volume = Arc::new(AtomicF32::new(1.0));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let deafened = Arc::new(AtomicBool::new(false));
    let loss_sender = Arc::new(AtomicUsize::new(0));
    let state = make_output_state(&output_volume, rms_sender, &deafened, loss_sender.clone());

    process_output(
        &source,
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        state,
        DecodeFrames::default(),
    )
    .unwrap();

    assert_eq!(writes.load(Ordering::Relaxed), 7);
    assert!(
        recorded
            .lock()
            .unwrap()
            .iter()
            .all(|frame| frame.len() == FRAME_SIZE),
        "each write should carry a full converted frame"
    );
    assert_eq!(
        loss_sender.load(Ordering::Relaxed),
        writes.load(Ordering::Relaxed) * 11
    );
}
