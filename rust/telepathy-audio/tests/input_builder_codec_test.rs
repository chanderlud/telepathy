#![cfg(not(target_family = "wasm"))]

//! Codec settings configured on [`AudioInputBuilder`] must reach the SEA
//! encoder that runs inside the input processor thread.

mod common;

use bytes::BytesMut;
use common::{PatternAudioInput, TEST_SAMPLE_RATE, bytes_to_i16_samples};
use std::sync::mpsc;
use telepathy_audio::FRAME_SIZE;
use telepathy_audio::devices::{MockAudioHost, MockAudioOutput};
use telepathy_audio::io::{AudioInputBuilder, CodecBitrateMode};
use telepathy_audio::sea::codec::file::SeaFileHeader;
use telepathy_audio::sea::decoder::SeaDecoder;
use telepathy_audio::sea::encoder::{
    EncoderSettings, MAX_VBR_EFFORT, RECOMMENDED_VBR_EFFORT, SeaEncoder,
};

const FRAMES: usize = 60;
const RESIDUAL_BITS: f32 = 3.0;

/// Half a second of voiced, speech-like audio: a 140 Hz glottal tone with
/// formant-like harmonics, a syllable-rate envelope, a short pause, and a
/// little deterministic breath noise so the encoder has real choices to make.
fn speech_like_samples() -> Vec<f32> {
    let mut noise_state: u32 = 0x1234_5678;
    (0..FRAMES * FRAME_SIZE)
        .map(|index| {
            let t = index as f32 / TEST_SAMPLE_RATE as f32;
            let tau = std::f32::consts::TAU;
            let voiced = (tau * 140.0 * t).sin() * 0.45
                + (tau * 280.0 * t).sin() * 0.25
                + (tau * 730.0 * t).sin() * 0.15
                + (tau * 1_090.0 * t).sin() * 0.08
                + (tau * 2_440.0 * t).sin() * 0.04;
            let envelope = if (0.22..0.27).contains(&t) {
                0.02
            } else {
                0.35 + 0.3 * (tau * 4.0 * t).sin().abs()
            };
            noise_state = noise_state
                .wrapping_mul(1_664_525)
                .wrapping_add(1_013_904_223);
            let noise = ((noise_state >> 8) as f32 / (1 << 24) as f32 - 0.5) * 0.03;
            (voiced * envelope + noise).clamp(-1.0, 1.0)
        })
        .collect()
}

/// Runs the samples through a real input stream on the mock host and returns
/// every buffer handed to the sink, in order.
fn run_input(codec: Option<(CodecBitrateMode, u8)>) -> Vec<Vec<u8>> {
    let host = MockAudioHost::new(
        PatternAudioInput::new(speech_like_samples()),
        TEST_SAMPLE_RATE as u32,
        MockAudioOutput,
        TEST_SAMPLE_RATE as u32,
    );
    let (sender, receiver) = mpsc::channel();
    let mut builder = AudioInputBuilder::new().callback(move |buffer| {
        let _ = sender.send(buffer.as_ref().to_vec());
    });
    if let Some((mode, effort)) = codec {
        builder = builder.codec(mode, RESIDUAL_BITS).codec_vbr_effort(effort);
    }
    let handle = builder.build(&host).expect("input stream should start");
    // the processor drops the sink once the pattern input is exhausted
    let buffers: Vec<Vec<u8>> = receiver.iter().collect();
    drop(handle);
    assert_eq!(
        buffers.len(),
        FRAMES,
        "every input frame should reach the sink"
    );
    buffers
}

/// The i16 frames the processor hands to its encoder, captured with the
/// codec disabled so the comparison does not depend on the f32→i16 path.
fn processor_frames() -> Vec<[i16; FRAME_SIZE]> {
    run_input(None)
        .iter()
        .map(|raw| {
            bytes_to_i16_samples(raw)
                .try_into()
                .expect("raw frames are FRAME_SIZE samples")
        })
        .collect()
}

fn encode_directly(frames: &[[i16; FRAME_SIZE]], vbr: bool, effort: u8) -> Vec<Vec<u8>> {
    let mut encoder = SeaEncoder::new(
        1,
        TEST_SAMPLE_RATE as u32,
        EncoderSettings {
            residual_bits: RESIDUAL_BITS,
            vbr,
            vbr_residual_beam_width: effort,
            ..EncoderSettings::default()
        },
    )
    .unwrap();
    frames
        .iter()
        .map(|frame| {
            let mut encoded = BytesMut::new();
            encoder.encode_frame(*frame, &mut encoded).unwrap();
            encoded.to_vec()
        })
        .collect()
}

/// Signal-to-noise ratio in dB of the decoded stream against the frames the
/// encoder was given.
fn decoded_snr_db(encoded: &[Vec<u8>], original: &[[i16; FRAME_SIZE]]) -> f64 {
    let mut decoder = SeaDecoder::new(SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: encoded[0].len() as u16,
        frames_per_chunk: FRAME_SIZE as u16,
        sample_rate: TEST_SAMPLE_RATE as u32,
    })
    .unwrap();
    let mut decoded = [0_i16; FRAME_SIZE];
    let (mut signal, mut noise) = (0.0_f64, 0.0_f64);
    for (chunk, frame) in encoded.iter().zip(original) {
        decoder.decode_frame(chunk, &mut decoded).unwrap();
        for (out, expected) in decoded.iter().zip(frame) {
            signal += (*expected as f64).powi(2);
            noise += (*out as f64 - *expected as f64).powi(2);
        }
    }
    10.0 * (signal / noise).log10()
}

#[test]
fn vbr_effort_reaches_the_encoder_and_improves_quality() {
    let frames = processor_frames();
    let fast = encode_directly(&frames, true, 0);
    let recommended = encode_directly(&frames, true, RECOMMENDED_VBR_EFFORT);
    assert_ne!(
        fast, recommended,
        "the signal must make the beam search choose differently"
    );

    assert_eq!(run_input(Some((CodecBitrateMode::Vbr, 0))), fast);
    let streamed = run_input(Some((CodecBitrateMode::Vbr, RECOMMENDED_VBR_EFFORT)));
    assert_eq!(streamed, recommended);

    let fast_snr = decoded_snr_db(&fast, &frames);
    let recommended_snr = decoded_snr_db(&streamed, &frames);
    assert!(
        recommended_snr > fast_snr + 0.2,
        "effort {RECOMMENDED_VBR_EFFORT} should beat the fast encoder: {recommended_snr:.2} dB vs {fast_snr:.2} dB"
    );
}

#[test]
fn vbr_effort_above_maximum_is_clamped() {
    let frames = processor_frames();
    assert_eq!(
        run_input(Some((CodecBitrateMode::Vbr, u8::MAX))),
        encode_directly(&frames, true, MAX_VBR_EFFORT)
    );
}

#[test]
fn vbr_effort_is_ignored_in_cbr_mode() {
    let frames = processor_frames();
    assert_eq!(
        run_input(Some((CodecBitrateMode::Cbr, RECOMMENDED_VBR_EFFORT))),
        encode_directly(&frames, false, 0)
    );
}
