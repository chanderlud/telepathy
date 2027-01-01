mod bit_packing;
mod decoder;
mod encoder_settings;
mod predictor_state;
mod refused_frames;
mod round_trips;
mod vbr;

use nnnoiseless::FRAME_SIZE;
use telepathy_audio::sea::codec::file::SeaFileHeader;
use telepathy_audio::sea::decoder::SeaDecoder;

const SAMPLE_RATE: u32 = 48_000;

fn sine_frame(samples_per_channel: usize, channels: usize, freq_hz: f32) -> [i16; FRAME_SIZE] {
    let mut frame = [0_i16; FRAME_SIZE];
    for i in 0..samples_per_channel {
        let t = i as f32 / SAMPLE_RATE as f32;
        let base = (2.0 * std::f32::consts::PI * freq_hz * t).sin();
        for ch in 0..channels {
            let sample = if ch == 0 {
                base
            } else {
                (2.0 * std::f32::consts::PI * (freq_hz + 55.0) * t).sin()
            };
            frame[i * channels + ch] = (sample * 16_000.0) as i16;
        }
    }
    frame
}

fn header_from_encoder(
    channels: u8,
    frames_per_chunk: u16,
    sample_rate: u32,
    chunk_size: u16,
) -> SeaFileHeader {
    SeaFileHeader {
        version: 1,
        channels,
        chunk_size,
        frames_per_chunk,
        sample_rate,
    }
}

fn max_abs_diff(a: &[i16], b: &[i16]) -> i32 {
    a.iter()
        .zip(b.iter())
        .map(|(lhs, rhs)| (*lhs as i32 - *rhs as i32).abs())
        .max()
        .unwrap_or(0)
}

fn rms(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }

    let energy = samples
        .iter()
        .map(|&sample| {
            let sample_f32 = sample as f32;
            sample_f32 * sample_f32
        })
        .sum::<f32>();
    (energy / samples.len() as f32).sqrt()
}

/// A decoder that accepts frames of up to `chunk_size` bytes.
fn mono_decoder(chunk_size: u16) -> SeaDecoder {
    SeaDecoder::new(header_from_encoder(
        1,
        FRAME_SIZE as u16,
        SAMPLE_RATE,
        chunk_size,
    ))
    .unwrap()
}

fn mean_abs_error(a: &[i16], b: &[i16]) -> u64 {
    a.iter()
        .zip(b.iter())
        .map(|(x, y)| (*x as i32 - *y as i32).unsigned_abs() as u64)
        .sum::<u64>()
        / a.len() as u64
}
