//! The decoder has to follow the predictor of the encoder, whose state each chunk carries.

use super::{SAMPLE_RATE, header_from_encoder, mono_decoder, sine_frame};
use bytes::BytesMut;
use nnnoiseless::FRAME_SIZE;
use telepathy_audio::sea::decoder::SeaDecoder;
use telepathy_audio::sea::encoder::{EncoderSettings, SeaEncoder};

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

/// A frame carries its own predictor state, so a peer can pick values whose
/// products overflow. They wrap in release builds and must not panic in debug.
#[test]
fn extreme_predictor_state_decodes_by_wrapping() {
    const PREDICTOR_STATE: std::ops::Range<usize> = 4..20;
    let mut encoder = SeaEncoder::new(1, SAMPLE_RATE, EncoderSettings::default()).unwrap();
    let mut encoded = BytesMut::new();
    encoder
        .encode_frame(sine_frame(FRAME_SIZE, 1, 440.0), &mut encoded)
        .unwrap();
    let decode_with_state = |state: [u8; 16]| {
        let mut frame = encoded.to_vec();
        frame[PREDICTOR_STATE].copy_from_slice(&state);
        let header = header_from_encoder(1, FRAME_SIZE as u16, SAMPLE_RATE, encoder.chunk_size());
        let mut decoded = [0_i16; FRAME_SIZE];
        SeaDecoder::new(header)
            .unwrap()
            .decode_frame(&frame, &mut decoded)
            .unwrap();
        decoded
    };

    let lowest_values: [u8; 16] = std::array::from_fn(|index| i16::MIN.to_le_bytes()[index % 2]);
    let extreme = decode_with_state(lowest_values);
    let zeroed = decode_with_state([0; 16]);

    // Four products of 2^30 add up to 2^32, which wraps to the same first
    // prediction as an empty state.
    assert_eq!(extreme[0], zeroed[0]);
}

/// Tones that a microphone clips drive the predictor weights past the range a
/// chunk header can carry. Every header holds the encoder's last four samples,
/// which must be the ones the decoder produced.
#[test]
fn decoder_stays_in_step_with_the_encoder_on_clipped_tones() {
    for (vbr, vbr_residual_beam_width, gain, frequency) in [
        (false, 0, 2.0, 1_400.0),
        (true, 0, 2.0, 1_400.0),
        (true, 1, 1.5, 2_250.0),
        (true, 2, 1.5, 2_300.0),
    ] {
        let settings = EncoderSettings {
            vbr,
            vbr_residual_beam_width,
            residual_bits: 5.0,
            ..EncoderSettings::default()
        };
        let mut encoder = SeaEncoder::new(1, SAMPLE_RATE, settings).unwrap();
        let mut decoder = None;
        let mut decoded = [0_i16; FRAME_SIZE];
        let mut encoded = BytesMut::new();
        for chunk in 0..12 {
            let frame = std::array::from_fn(|index| {
                let time = (chunk * FRAME_SIZE + index) as f64 / SAMPLE_RATE as f64;
                let tone = (2.0 * std::f64::consts::PI * frequency * time).sin();
                (tone * gain * i16::MAX as f64) as i16
            });
            encoder.encode_frame(frame, &mut encoded).unwrap();
            let decoder = decoder.get_or_insert_with(|| mono_decoder(encoder.chunk_size()));

            assert_eq!(
                carried_history(&encoded, 1),
                decoded[FRAME_SIZE - 4..],
                "chunk {chunk} of {frequency} Hz, vbr {vbr}, effort {vbr_residual_beam_width}"
            );
            decoder.decode_frame(&encoded, &mut decoded).unwrap();
        }
    }
}

/// The decoder has to follow the encoder for every layout, and the output for each is
/// pinned. A changed hash means that the encoder's output changed.
#[test]
fn every_layout_stays_in_step_and_keeps_its_output() {
    let mut noise = 0x9E37_79B9_7F4A_7C15_u64;
    let signal: Vec<[i16; FRAME_SIZE]> = (0..4)
        .map(|chunk| {
            std::array::from_fn(|index| {
                noise ^= noise << 13;
                noise ^= noise >> 7;
                noise ^= noise << 17;
                let triangle = ((chunk * FRAME_SIZE + index) % 96) as i32 * 400 - 19_200;
                let gain = [1, 2, 0, 1][chunk];
                ((triangle + (noise % 4_000) as i32 - 2_000) * gain).clamp(-32_768, 32_767) as i16
            })
        })
        .collect();

    let mut hashes = Vec::new();
    for vbr in [false, true] {
        for channels in [1_u8, 2, 4, 8] {
            let frames_per_chunk = (FRAME_SIZE / channels as usize) as u16;
            let mut layout_hash = FNV_OFFSET;
            for (scale_factor_frames, scale_factor_bits, residual_bits) in (1..=8)
                .map(|bits| (20, bits, 3.0))
                .chain((1..=8).map(|bits| (20, 4, bits as f32)))
                .chain([(1, 4, 3.0), (5, 4, 6.5), (10, 5, 4.0), (60, 4, 5.0)])
            {
                let settings = EncoderSettings {
                    scale_factor_bits,
                    scale_factor_frames,
                    residual_bits,
                    frames_per_chunk,
                    vbr,
                    vbr_residual_beam_width: 0,
                };
                layout_hash = hash_in_step(layout_hash, channels, settings, &signal);
            }
            hashes.push((vbr, channels, layout_hash));
        }
    }
    assert_eq!(
        hashes,
        [
            (false, 1, 0xc776_203a_ae55_81a4),
            (false, 2, 0xd6c8_a832_1138_62af),
            (false, 4, 0x166d_d8ac_eb99_1cde),
            (false, 8, 0x81f4_6237_e13b_a35e),
            (true, 1, 0xde8d_1676_30fa_680b),
            (true, 2, 0x53a4_bfe3_dc78_985c),
            (true, 4, 0x3f9c_e529_9a05_d465),
            (true, 8, 0x0b93_3b6e_8f9d_a4b6),
        ]
    );
}

/// The beam search, the split between 7 and 8 bits and the penalty on large weights only
/// show in the output for some settings and for loud audio. A changed hash means that the
/// encoder's output changed.
#[test]
fn every_effort_stays_in_step_and_keeps_its_output_on_loud_audio() {
    // A clipped tone after a quiet start, with a beat that keeps the channels apart. The
    // sine of `libm` gives the same samples on every platform.
    let signal: [[i16; FRAME_SIZE]; 5] = std::array::from_fn(|chunk| {
        std::array::from_fn(|index| {
            let time = (chunk * FRAME_SIZE + index) as f64 / SAMPLE_RATE as f64;
            let tone = libm::sin(2.0 * std::f64::consts::PI * 1_950.0 * time);
            let beat = libm::sin(2.0 * std::f64::consts::PI * 310.0 * time);
            let gain = [0.2, 1.5, 1.5, 0.6, 1.5][chunk];
            ((tone + beat * 0.2) * gain * i16::MAX as f64) as i16
        })
    });

    let mut hashes = Vec::new();
    for (vbr, vbr_residual_beam_width) in [(false, 0), (true, 0), (true, 1), (true, 2), (true, 6)] {
        let mut effort_hash = FNV_OFFSET;
        for (channels, scale_factor_frames, residual_bits) in [
            (1_u8, 20_u8, 1.0),
            (1, 20, 1.6),
            (1, 20, 2.0),
            (1, 20, 3.3),
            (1, 20, 5.0),
            (1, 20, 6.7),
            (1, 20, 7.6),
            (1, 20, 7.8),
            (1, 20, 8.0),
            (1, 10, 5.0),
            (2, 20, 5.0),
            (4, 10, 6.0),
        ] {
            let frames_per_chunk = (FRAME_SIZE / channels as usize) as u16;
            let settings = EncoderSettings {
                scale_factor_frames,
                residual_bits,
                frames_per_chunk,
                vbr,
                vbr_residual_beam_width,
                ..EncoderSettings::default()
            };
            effort_hash = hash_in_step(effort_hash, channels, settings, &signal);
        }
        hashes.push((vbr, vbr_residual_beam_width, effort_hash));
    }
    assert_eq!(
        hashes,
        [
            (false, 0, 0x81f0_7d37_4995_7d99),
            (true, 0, 0x1c04_998f_6a0c_8164),
            (true, 1, 0xdaed_5e51_9f0f_1318),
            (true, 2, 0xe076_89ef_94b3_60cc),
            (true, 6, 0xbbaf_2732_178d_4a03),
        ]
    );
}

/// Encodes the signal and checks that the decoder follows. Returns `hash` continued with
/// the encoded chunks (FNV-1a).
fn hash_in_step(
    mut hash: u64,
    channels: u8,
    settings: EncoderSettings,
    signal: &[[i16; FRAME_SIZE]],
) -> u64 {
    let frames_per_chunk = settings.frames_per_chunk;
    let mut encoder = SeaEncoder::new(channels, SAMPLE_RATE, settings.clone()).unwrap();
    let mut decoder = None;
    let mut decoded = [0_i16; FRAME_SIZE];
    let mut encoded = BytesMut::new();
    for frame in signal {
        encoder.encode_frame(*frame, &mut encoded).unwrap();
        for &byte in &encoded {
            hash = (hash ^ byte as u64).wrapping_mul(0x0100_0000_01b3);
        }
        let decoder = decoder.get_or_insert_with(|| {
            SeaDecoder::new(header_from_encoder(
                channels,
                frames_per_chunk,
                SAMPLE_RATE,
                encoder.chunk_size(),
            ))
            .unwrap()
        });
        assert_eq!(
            carried_history(&encoded, channels as usize),
            decoded[FRAME_SIZE - 4 * channels as usize..],
            "{channels} channels, {settings:?}"
        );
        decoder.decode_frame(&encoded, &mut decoded).unwrap();
    }
    hash
}

/// The last four samples of each channel that a chunk header carries, interleaved.
fn carried_history(encoded: &[u8], channels: usize) -> Vec<i16> {
    const STATE_BYTES: usize = 16;
    (0..4)
        .flat_map(|sample| {
            (0..channels).map(move |channel| {
                let at = 4 + channel * STATE_BYTES + sample * 2;
                i16::from_le_bytes([encoded[at], encoded[at + 1]])
            })
        })
        .collect()
}
