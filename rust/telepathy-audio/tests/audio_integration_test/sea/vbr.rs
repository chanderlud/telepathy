use super::mean_abs_error;
use telepathy_audio::sea::codec::file::{SeaFile, SeaFileHeader};
use telepathy_audio::sea::encoder::EncoderSettings;

fn header() -> SeaFileHeader {
    SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: 0,
        frames_per_chunk: 480,
        sample_rate: 48_000,
    }
}

fn synthetic_frame() -> [i16; 480] {
    let mut frame = [0i16; 480];
    for (i, sample) in frame.iter_mut().enumerate() {
        let a = ((i as i32 * 73) % 2200) - 1100;
        let b = ((i as i32 * 19) % 500) - 250;
        *sample = (a * 10 + b * 8) as i16;
    }
    frame
}

fn vbr_settings(beam_width: u8) -> EncoderSettings {
    EncoderSettings {
        vbr: true,
        vbr_residual_beam_width: beam_width,
        ..EncoderSettings::default()
    }
}

#[test]
fn vbr_end_to_end_frame_round_trip() {
    let input = synthetic_frame();

    let mut encoder_file = SeaFile::new(header(), &vbr_settings(0)).unwrap();
    let mut encoded_frame = Vec::new();
    encoder_file.make_chunk(&input, &mut encoded_frame).unwrap();

    let mut decoder_file = SeaFile::new_for_decoding(encoder_file.header.clone()).unwrap();
    let mut decoded = [0i16; 480];
    decoder_file
        .samples_from_frame(&encoded_frame, &mut decoded)
        .unwrap();

    let mae = mean_abs_error(&input, &decoded);
    assert!(mae <= 2500, "mae too high: {mae}");
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// The hashes are FNV-1a over chunks from master (4f09504), before the v0.8.0
/// port. Upstream's width map would change the output at 7.8 and 8.0 bits.
#[test]
fn fast_mode_matches_master_output_byte_for_byte() {
    let expected: [(f32, usize, u64); 6] = [
        (2.0, 121, 0x3a8a_8066_3f3d_9e44),
        (3.0, 181, 0xaaa9_29a6_1297_ec26),
        (5.0, 301, 0x4414_bcf8_4c28_909c),
        (7.0, 421, 0xdbe9_d1bd_9c42_7b40),
        (7.8, 471, 0x99d2_8ca2_a691_837f),
        (8.0, 481, 0x5714_b470_08d8_4989),
    ];
    let input = synthetic_frame();

    for (residual_bits, chunk_size, hash) in expected {
        let settings = EncoderSettings {
            vbr: true,
            residual_bits,
            ..EncoderSettings::default()
        };
        let mut encoder_file = SeaFile::new(header(), &settings).unwrap();
        let mut encoded = Vec::new();
        encoder_file.make_chunk(&input, &mut encoded).unwrap();

        assert_eq!(encoded.len(), chunk_size, "bits={residual_bits}");
        assert_eq!(fnv1a(&encoded), hash, "bits={residual_bits}");
    }
}

#[test]
fn beam_effort_levels_keep_legacy_chunk_format_and_decode() {
    let input = synthetic_frame();

    for beam_width in [1u8, 2, 3, 4, 5, 6, 200] {
        let mut encoder_file = SeaFile::new(header(), &vbr_settings(beam_width)).unwrap();
        let mut encoded_frame = Vec::new();
        encoder_file.make_chunk(&input, &mut encoded_frame).unwrap();

        // The VBR chunk type.
        assert_eq!(encoded_frame[0], 0x02, "beam_width={beam_width}");

        let mut decoder_file = SeaFile::new_for_decoding(encoder_file.header.clone()).unwrap();
        let mut decoded = [0i16; 480];
        decoder_file
            .samples_from_frame(&encoded_frame, &mut decoded)
            .unwrap();

        let mae = mean_abs_error(&input, &decoded);
        assert!(mae <= 2500, "mae too high: {mae} (beam_width={beam_width})");
    }
}

/// Silence makes the greedy path win, which copies from a buffer shorter than
/// the beam's fixed-size arrays.
#[test]
fn short_periods_round_trip_through_the_beam_fallback() {
    for vbr_residual_beam_width in [1u8, 6] {
        let settings = EncoderSettings {
            vbr: true,
            residual_bits: 5.0,
            scale_factor_frames: 10,
            vbr_residual_beam_width,
            ..EncoderSettings::default()
        };
        for input in [[0i16; 480], synthetic_frame()] {
            let mut encoder_file = SeaFile::new(header(), &settings).unwrap();
            let mut encoded = Vec::new();
            encoder_file.make_chunk(&input, &mut encoded).unwrap();
            assert_eq!(encoded[0], 0x02);

            let mut decoder_file = SeaFile::new_for_decoding(encoder_file.header.clone()).unwrap();
            let mut decoded = [0i16; 480];
            decoder_file
                .samples_from_frame(&encoded, &mut decoded)
                .unwrap();
            assert!(mean_abs_error(&input, &decoded) <= 2500, "mae too high");
        }
    }
}

#[test]
fn long_periods_fall_back_to_scalar_encode() {
    let settings = EncoderSettings {
        vbr: true,
        residual_bits: 5.0,
        scale_factor_frames: 40,
        vbr_residual_beam_width: 4,
        ..EncoderSettings::default()
    };
    let input = synthetic_frame();
    let mut encoder_file = SeaFile::new(header(), &settings).unwrap();
    let mut encoded = Vec::new();
    encoder_file.make_chunk(&input, &mut encoded).unwrap();
    assert_eq!(encoded[0], 0x02);

    let mut decoder_file = SeaFile::new_for_decoding(encoder_file.header.clone()).unwrap();
    let mut decoded = [0i16; 480];
    decoder_file
        .samples_from_frame(&encoded, &mut decoded)
        .unwrap();
    assert!(mean_abs_error(&input, &decoded) <= 2500, "mae too high");
}

/// The other tests still pass when the refinement does nothing, so this pins
/// its output. The hash it must differ from is the fast encoder's.
#[test]
fn beam_effort_changes_output_and_matches_golden() {
    let input = synthetic_frame();
    let settings = EncoderSettings {
        vbr: true,
        residual_bits: 5.0,
        vbr_residual_beam_width: 2,
        ..EncoderSettings::default()
    };
    let mut encoder_file = SeaFile::new(header(), &settings).unwrap();
    let mut encoded = Vec::new();
    encoder_file.make_chunk(&input, &mut encoded).unwrap();

    assert_eq!(encoded.len(), 298);
    assert_ne!(
        fnv1a(&encoded),
        0x4414_bcf8_4c28_909c,
        "beam output equals fast output"
    );
    assert_eq!(
        fnv1a(&encoded),
        0x15c0_970b_68cc_ff8f,
        "beam output changed"
    );

    let mut decoder_file = SeaFile::new_for_decoding(encoder_file.header.clone()).unwrap();
    let mut decoded = [0i16; 480];
    decoder_file
        .samples_from_frame(&encoded, &mut decoded)
        .unwrap();
    assert!(mean_abs_error(&input, &decoded) <= 2500);
}

/// A broken LMS hand-off between periods or chunks shows up as a large error.
#[test]
fn beam_refinement_improves_multi_chunk_decoded_error() {
    fn decoded_sse(vbr_residual_beam_width: u8) -> u64 {
        let settings = EncoderSettings {
            vbr: true,
            residual_bits: 5.0,
            vbr_residual_beam_width,
            ..EncoderSettings::default()
        };
        let mut encoder_file = SeaFile::new(header(), &settings).unwrap();
        let mut decoder_file = None;
        let mut decoded = [0i16; 480];
        let mut sse = 0u64;
        for chunk in 0..64 {
            let mut frame = [0i16; 480];
            for (i, sample) in frame.iter_mut().enumerate() {
                let t = (chunk * 480 + i) as f32;
                *sample = ((t * 0.05 + (t * 0.013).sin() * 3.0).sin() * 12_000.0) as i16;
            }
            let mut encoded = Vec::new();
            encoder_file.make_chunk(&frame, &mut encoded).unwrap();
            let decoder = decoder_file.get_or_insert_with(|| {
                SeaFile::new_for_decoding(encoder_file.header.clone()).unwrap()
            });
            decoder.samples_from_frame(&encoded, &mut decoded).unwrap();
            sse += frame
                .iter()
                .zip(decoded.iter())
                .map(|(a, b)| (*a as i64 - *b as i64).pow(2) as u64)
                .sum::<u64>();
        }
        sse
    }

    let fast = decoded_sse(0);
    let refined = decoded_sse(4);
    // 1.5x in SSE is 1.8 dB, and the measured margin is about 2.8 dB.
    assert!(
        refined * 3 < fast * 2,
        "beam sse {refined} should be well below fast sse {fast}"
    );
}

/// Floor division as in Python, which generated the golden hashes.
fn floor_div(a: i64, b: i64) -> i64 {
    let q = a / b;
    if a % b != 0 && (a < 0) != (b < 0) {
        q - 1
    } else {
        q
    }
}

/// Integer-only deterministic signal (500 Hz triangle + LCG noise with a
/// per-chunk gain step) so the exact bytes can be reproduced outside Rust.
fn multichunk_signal(chunks: usize) -> Vec<i16> {
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    (0..480 * chunks)
        .map(|i| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let noise = floor_div((state >> 48) as i64 - 32_768, 16);
            let p = (i % 96) as i64;
            let triangle = if p < 48 { p * 250 } else { (96 - p) * 250 } - 6000;
            let gain = [1i64, 0, 3, 2][(i / 480) % 4];
            floor_div((triangle + noise) * gain, 3) as i16
        })
        .collect()
}

/// The hashes are FNV-1a over all 32 chunks from master (4f09504).
#[test]
fn fast_mode_matches_master_across_chunks() {
    let signal = multichunk_signal(32);
    let expected: [(f32, u64); 4] = [
        (3.0, 0x9bbb_5307_00ff_caac),
        (5.0, 0xc038_08d9_7658_9fae),
        (7.8, 0xe31a_0856_9734_594b),
        (8.0, 0x67f6_611a_ec7e_b31d),
    ];
    for (residual_bits, hash) in expected {
        let settings = EncoderSettings {
            vbr: true,
            residual_bits,
            ..EncoderSettings::default()
        };
        let mut encoder_file = SeaFile::new(header(), &settings).unwrap();
        let mut stream = Vec::new();
        for frame in signal.as_chunks::<480>().0 {
            let mut encoded = Vec::new();
            encoder_file.make_chunk(frame, &mut encoded).unwrap();
            stream.extend_from_slice(&encoded);
        }
        assert_eq!(fnv1a(&stream), hash, "bits={residual_bits}");
    }
}
