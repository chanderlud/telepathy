mod processor;
mod sea;
mod wav;

use super::playback::{FADE_FRAMES, fade_gain};
use super::source::open_frame_source;
use crate::format::AudioFormat;
use crate::internal::utils::db_to_multiplier;
use crate::sea::codec::file::SeaFileHeader;
use crate::sea::encoder::{EncoderSettings, SeaEncoder};
use bytes::BytesMut;
use nnnoiseless::FRAME_SIZE;

fn assert_samples_close(actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len());
    for (idx, (actual, expected)) in actual.iter().zip(expected.iter()).enumerate() {
        assert!(
            (actual - expected).abs() < 1e-4,
            "sample {idx} mismatch: expected {expected}, got {actual}"
        );
    }
}

fn make_wav_header(
    channels: u16,
    sample_rate: u32,
    audio_format: u16,
    bits_per_sample: u16,
) -> Vec<u8> {
    let mut header = vec![0u8; 44];
    let bytes_per_sample = bits_per_sample / 8;
    let block_align = channels.saturating_mul(bytes_per_sample);
    let byte_rate = sample_rate.saturating_mul(block_align as u32);

    header[0..4].copy_from_slice(b"RIFF");
    header[8..12].copy_from_slice(b"WAVE");
    header[12..16].copy_from_slice(b"fmt ");
    header[16..20].copy_from_slice(&16u32.to_le_bytes());
    header[20..22].copy_from_slice(&audio_format.to_le_bytes());
    header[22..24].copy_from_slice(&channels.to_le_bytes());
    header[24..28].copy_from_slice(&sample_rate.to_le_bytes());
    header[28..32].copy_from_slice(&byte_rate.to_le_bytes());
    header[32..34].copy_from_slice(&block_align.to_le_bytes());
    header[34..36].copy_from_slice(&bits_per_sample.to_le_bytes());
    header[36..40].copy_from_slice(b"data");
    header
}

fn make_i16_wav(channels: u16, sample_rate: u32, samples: &[i16]) -> Vec<u8> {
    let mut bytes = make_wav_header(channels, sample_rate, 1, 16);
    let data_len = (samples.len() * 2) as u32;
    let riff_len = 36 + data_len;
    bytes[4..8].copy_from_slice(&riff_len.to_le_bytes());
    bytes[40..44].copy_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

/// A SEA file holding `chunk_count` chunks of a quiet ramp.
fn make_sea(channels: u8, sample_rate: u32, chunk_count: usize) -> Vec<u8> {
    let frames_per_chunk = (FRAME_SIZE / channels as usize) as u16;
    let settings = EncoderSettings {
        frames_per_chunk,
        scale_factor_frames: frames_per_chunk.min(20) as u8,
        ..Default::default()
    };
    let mut encoder = SeaEncoder::new(channels, sample_rate, settings).unwrap();
    let mut chunks = Vec::new();
    let mut chunk = BytesMut::new();
    for _ in 0..chunk_count {
        let samples = std::array::from_fn(|index| index as i16);
        encoder.encode_frame(samples, &mut chunk).unwrap();
        chunks.extend_from_slice(&chunk);
    }

    let mut file = SeaFileHeader {
        version: 1,
        channels,
        chunk_size: encoder.chunk_size(),
        frames_per_chunk,
        sample_rate,
    }
    .serialize()
    .to_vec();
    file.extend_from_slice(&chunks);
    file
}

fn riff_chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut chunk = id.to_vec();
    chunk.extend_from_slice(&(body.len() as u32).to_le_bytes());
    chunk.extend_from_slice(body);
    if body.len() % 2 == 1 {
        chunk.push(0);
    }
    chunk
}

fn riff_file(chunks: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = b"RIFF\0\0\0\0WAVE".to_vec();
    bytes.extend(chunks.iter().flatten());
    let riff_len = bytes.len() as u32 - 8;
    bytes[4..8].copy_from_slice(&riff_len.to_le_bytes());
    bytes
}

/// See audio-3 in docs/findings/2026-12-18-network-race-audit/audio.md.
#[test]
fn cancel_fade_ramps_monotonically_to_silence_within_fade_frames() {
    let gains: Vec<f32> = (0..FADE_FRAMES).map(fade_gain).collect();
    assert!(gains[0] < 1.0 && gains[0] > 0.9, "first gain {}", gains[0]);
    assert!(
        gains.windows(2).all(|pair| pair[1] < pair[0]),
        "the fade must decrease every frame: {gains:?}"
    );
    assert_eq!(
        gains[FADE_FRAMES - 1],
        0.0,
        "the last faded frame must be silent so the zero fill that follows is continuous"
    );
    let max_step = gains
        .windows(2)
        .map(|pair| pair[0] - pair[1])
        .fold(0_f32, f32::max);
    assert!(max_step <= 1.0 / FADE_FRAMES as f32 + f32::EPSILON);
}

#[test]
fn test_db_to_multiplier() {
    assert!((db_to_multiplier(0.0) - 1.0).abs() < 0.001);

    assert!((db_to_multiplier(-20.0) - 0.1).abs() < 0.001);

    assert!((db_to_multiplier(20.0) - 10.0).abs() < 0.001);
}

#[test]
fn open_frame_source_accepts_supported_formats() {
    for sample_rate in [8_000, 44_100, 48_000, 96_000, 192_000] {
        for channels in [1_u8, 2, 8] {
            let samples = vec![1_000_i16; FRAME_SIZE];
            let wav = make_i16_wav(channels.into(), sample_rate, &samples);
            let sea = make_sea(channels, sample_rate, 1);

            for (kind, bytes) in [("WAV", wav), ("SEA", sea)] {
                let source = open_frame_source(bytes).unwrap_or_else(|error| {
                    panic!("{kind} at {sample_rate} Hz with {channels} channels: {error}")
                });
                assert_eq!(
                    source.format(),
                    AudioFormat::new(channels.into(), sample_rate).unwrap()
                );
                assert_eq!(source.total_frame_count(), FRAME_SIZE / channels as usize);
            }
        }
    }
}

#[test]
fn open_frame_source_rejects_unplayable_files() {
    let samples = vec![1_000_i16; FRAME_SIZE];
    let wav = make_i16_wav(1, 48_000, &samples);
    let sea = make_sea(1, 48_000, 2);

    let cases = [
        ("WAV at 1 Hz", make_i16_wav(1, 1, &samples)),
        ("WAV below the range", make_i16_wav(1, 7_999, &samples)),
        ("WAV above the range", make_i16_wav(1, 192_001, &samples)),
        (
            "WAV at the highest rate",
            make_i16_wav(1, u32::MAX, &samples),
        ),
        ("nine-channel WAV", make_i16_wav(9, 48_000, &samples)),
        ("480-channel WAV", make_i16_wav(480, 8_009, &samples)),
        ("SEA at 1 Hz", make_sea(1, 1, 1)),
        ("SEA above the range", make_sea(1, 192_001, 1)),
        ("SEA at the highest rate", make_sea(1, u32::MAX, 1)),
        ("twelve-channel SEA", make_sea(12, 48_000, 1)),
        ("240-channel SEA", make_sea(240, 8_009, 1)),
        ("empty file", Vec::new()),
        ("WAV cut inside the header", wav[..43].to_vec()),
        ("WAV cut after the header", wav[..44].to_vec()),
        ("WAV cut inside the first frame", wav[..45].to_vec()),
        ("SEA cut inside the header", sea[..13].to_vec()),
        ("SEA cut after the header", sea[..14].to_vec()),
        (
            "SEA cut inside the last chunk",
            sea[..sea.len() - 1].to_vec(),
        ),
    ];

    let accepted: Vec<&str> = cases
        .into_iter()
        .filter(|(_, bytes)| open_frame_source(bytes.clone()).is_ok())
        .map(|(name, _)| name)
        .collect();
    assert!(accepted.is_empty(), "accepted: {accepted:?}");
}
