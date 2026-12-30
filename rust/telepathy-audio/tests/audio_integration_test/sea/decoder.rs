use super::max_abs_diff;
use bytes::BytesMut;
use nnnoiseless::FRAME_SIZE;
use std::f64::consts::PI;
use telepathy_audio::sea::codec::SeaError;
use telepathy_audio::sea::codec::file::{SeaFile, SeaFileHeader};
use telepathy_audio::sea::decoder::SeaDecoder;
use telepathy_audio::sea::encoder::{EncoderSettings, SeaEncoder};

fn sine_frame(sample_rate: f64, frequency: f64, amplitude: f64) -> [i16; FRAME_SIZE] {
    std::array::from_fn(|i| {
        let sample = (2.0 * PI * frequency * i as f64 / sample_rate).sin() * amplitude;
        sample as i16
    })
}

#[test]
fn sea_decoder_new_and_get_header_round_trip() {
    let header = SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: 64,
        frames_per_chunk: 480,
        sample_rate: 48_000,
    };
    let decoder = SeaDecoder::new(header.clone()).unwrap();
    let actual = decoder.get_header();

    assert_eq!(actual.version, header.version);
    assert_eq!(actual.channels, header.channels);
    assert_eq!(actual.chunk_size, header.chunk_size);
    assert_eq!(actual.frames_per_chunk, header.frames_per_chunk);
    assert_eq!(actual.sample_rate, header.sample_rate);
}

#[test]
fn decode_frame_rejects_too_short_slice() {
    let header = SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: 64,
        frames_per_chunk: 480,
        sample_rate: 16_000,
    };
    let mut decoder = SeaDecoder::new(header).unwrap();
    let encoded = vec![0u8; 63];
    let mut output = [0i16; FRAME_SIZE];

    let result = decoder.decode_frame(&encoded, &mut output);
    assert!(matches!(result, Err(SeaError::InvalidFrame)));
}

#[test]
fn decode_frame_rejects_bad_chunk_type() {
    let header = SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: 64,
        frames_per_chunk: 480,
        sample_rate: 16_000,
    };
    let mut decoder = SeaDecoder::new(header).unwrap();
    let mut encoded = vec![0u8; 64];
    encoded[0] = 0xFF;
    let mut output = [0i16; FRAME_SIZE];

    let result = decoder.decode_frame(&encoded, &mut output);
    assert!(matches!(result, Err(SeaError::InvalidFrame)));
}

#[test]
fn decode_frame_accepts_valid_cbr_frame() {
    let mut encoder = SeaEncoder::new(1, 16_000, EncoderSettings::default()).unwrap();
    let input = sine_frame(16_000.0, 440.0, 16_000.0);
    let mut encoded = BytesMut::new();
    encoder.encode_frame(input, &mut encoded).unwrap();

    let header = SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: encoder.chunk_size(),
        frames_per_chunk: 480,
        sample_rate: 16_000,
    };
    let mut decoder = SeaDecoder::new(header).unwrap();
    let mut output = [0i16; FRAME_SIZE];
    decoder.decode_frame(&encoded, &mut output).unwrap();

    assert!(max_abs_diff(&input, &output) <= 500);
}

#[test]
fn decode_frame_accepts_valid_vbr_frame() {
    let settings = EncoderSettings {
        vbr: true,
        ..Default::default()
    };
    let mut encoder = SeaEncoder::new(1, 16_000, settings).unwrap();
    let input = sine_frame(16_000.0, 440.0, 16_000.0);
    let mut encoded = BytesMut::new();
    encoder.encode_frame(input, &mut encoded).unwrap();

    let header = SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: encoder.chunk_size(),
        frames_per_chunk: 480,
        sample_rate: 16_000,
    };
    let mut decoder = SeaDecoder::new(header).unwrap();
    let mut output = [0i16; FRAME_SIZE];
    decoder.decode_frame(&encoded, &mut output).unwrap();

    assert!(max_abs_diff(&input, &output) <= 2_000);
}

fn synthetic_frame() -> [i16; 480] {
    let mut frame = [0i16; 480];
    for (i, sample) in frame.iter_mut().enumerate() {
        let a = ((i as i32 * 89) % 2100) - 1050;
        let b = ((i as i32 * 23) % 460) - 230;
        *sample = (a * 11 + b * 7) as i16;
    }
    frame
}

fn header() -> SeaFileHeader {
    SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: 0,
        frames_per_chunk: 480,
        sample_rate: 16_000,
    }
}

#[test]
fn decode_rejects_inconsistent_scale_factor_bits_across_chunks() {
    let input = synthetic_frame();
    let mut file = SeaFile::new(header(), &EncoderSettings::default()).unwrap();
    let mut encoded = Vec::new();
    file.make_chunk(&input, &mut encoded).unwrap();

    let mut corrupted = encoded.clone();
    // Flip the scale_factor_bits nibble from its encoded value to a
    // different valid value (1..=8) without changing the rest.
    let original_bits = corrupted[1] >> 4;
    let mutated_bits = if original_bits == 4 { 5 } else { 4 };
    corrupted[1] = (mutated_bits << 4) | (corrupted[1] & 0b1111);

    let mut decoder_file = SeaFile::new_for_decoding(file.header.clone()).unwrap();
    let mut decoded = [0i16; 480];
    assert!(matches!(
        decoder_file.samples_from_frame(&corrupted, &mut decoded),
        Err(SeaError::InvalidFrame)
    ));
}
