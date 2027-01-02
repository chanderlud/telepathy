//! What becomes of the captured frames: encoding, noise suppression and resampling.

use super::run_input_processor;
use crate::doubles::{
    PatternAudioInput, TEST_SAMPLE_RATE, TestAudioInput, bytes_to_i16_samples, patterned_samples,
};
use bytes::Bytes;
use nnnoiseless::DenoiseState;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use telepathy_audio::FRAME_SIZE;
use telepathy_audio::adapters::MpscSink;
use telepathy_audio::processor::{InputEffects, InputProcessorState, process_input};
use telepathy_audio::sea::codec::file::SeaFileHeader;
use telepathy_audio::sea::decoder::SeaDecoder;
use telepathy_audio::sea::encoder::{EncoderSettings, SeaEncoder};

const TEST_FRAMES: usize = 100;

#[test]
fn input_processor_encodes_frames_with_sea() {
    let total_samples = FRAME_SIZE * 10;
    let input = TestAudioInput::new(total_samples);
    let (tx, rx) = mpsc::channel::<Bytes>();
    let encoder = SeaEncoder::new(1, TEST_SAMPLE_RATE as u32, EncoderSettings::default()).unwrap();

    let handle = thread::spawn(move || {
        process_input(
            input,
            &MpscSink::new(tx),
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            InputProcessorState::default(),
            InputEffects::fixed(None, Some(encoder)),
        )
    });

    let mut encoded_frames = Vec::new();
    for _ in 0..10 {
        let buf = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("expected encoded frame");
        assert!(buf.as_ref().len() < FRAME_SIZE * 2);
        encoded_frames.push(Bytes::copy_from_slice(buf.as_ref()));
    }

    handle.join().unwrap().unwrap();

    let header = SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: encoded_frames[0].len() as u16,
        frames_per_chunk: FRAME_SIZE as u16,
        sample_rate: TEST_SAMPLE_RATE as u32,
    };
    let mut decoder = SeaDecoder::new(header).unwrap();
    let mut decoded = [0_i16; FRAME_SIZE];
    for frame in encoded_frames {
        decoder.decode_frame(&frame, &mut decoded).unwrap();
        assert_eq!(decoded.len(), FRAME_SIZE);
        assert!(decoded.iter().any(|sample| sample.abs() > 1_000));
    }
}

#[test]
fn input_processor_passes_all_frames_with_denoiser() {
    let input_rate = 16_000;
    let output_rate = TEST_SAMPLE_RATE;
    let total_samples = FRAME_SIZE * TEST_FRAMES;
    let input = TestAudioInput::new(total_samples);

    let (output_tx, output_rx) = mpsc::channel::<Bytes>();

    let denoiser = Some(DenoiseState::new());
    let state = InputProcessorState::default();

    let handle = thread::spawn(move || {
        process_input(
            input,
            &MpscSink::new(output_tx),
            input_rate,
            output_rate,
            state,
            InputEffects::fixed(denoiser, None),
        )
    });

    let expected_frames = total_samples * output_rate / input_rate / FRAME_SIZE;
    let mut frames_received: Vec<Vec<i16>> = Vec::new();
    while frames_received.len() < expected_frames + 2 {
        match output_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(frame) => {
                assert_eq!(frame.as_ref().len(), FRAME_SIZE * 2);
                let decoded = bytes_to_i16_samples(frame.as_ref());
                assert_eq!(decoded.len(), FRAME_SIZE);
                assert!(decoded.iter().all(|s| (*s as i32) >= i16::MIN as i32));
                assert!(decoded.iter().all(|s| (*s as i32) <= i16::MAX as i32));
                frames_received.push(decoded)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("timeout waiting for denoised frames"),
        }
    }

    handle
        .join()
        .expect("Input processor panicked")
        .expect("Input processor failed");

    assert!(frames_received.len().abs_diff(expected_frames) <= 1);
    assert!(
        frames_received
            .iter()
            .flatten()
            .any(|sample| sample.abs() > 100)
    );
}

/// At these rates the resampler regularly holds a whole output frame already
/// and asks for no input, which must not be taken for the end of the stream.
#[test]
fn input_processor_continues_when_the_resampler_needs_no_input() {
    for (input_rate, output_rate) in [
        (22_050, 48_000),
        (11_025, 48_000),
        (48_000, 44_100),
        (44_100, 96_000),
    ] {
        let (sender, receiver) = mpsc::channel();
        run_input_processor(
            PatternAudioInput::new(patterned_samples(input_rate)),
            MpscSink::new(sender),
            input_rate,
            output_rate,
            None,
            InputProcessorState::default(),
        );

        let frames = receiver.try_iter().count();
        let whole_second = output_rate / FRAME_SIZE;
        assert!(
            (whole_second - 6..=whole_second).contains(&frames),
            "{input_rate} Hz to {output_rate} Hz sent {frames} of {whole_second} frames"
        );
    }
}

/// The resampler and RNNoise both panic on NaN, so a bad sample from a device
/// must not reach either of them.
#[test]
fn input_processor_survives_samples_that_are_not_finite() {
    for input_rate in [48_000, 44_100, 22_050] {
        let mut samples = patterned_samples(input_rate);
        for (offset, bad) in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX]
            .into_iter()
            .enumerate()
        {
            samples[input_rate / 4 + offset * FRAME_SIZE] = bad;
        }
        let (sender, receiver) = mpsc::channel();
        run_input_processor(
            PatternAudioInput::new(samples),
            MpscSink::new(sender),
            input_rate,
            TEST_SAMPLE_RATE,
            Some(DenoiseState::new()),
            InputProcessorState::default(),
        );
        let frames = receiver.try_iter().count();
        assert!(frames >= 94, "{input_rate} Hz sent {frames} of 100 frames");
    }
}
