use bytes::BytesMut;
use nnnoiseless::FRAME_SIZE;
use telepathy_audio::sea::{
    codec::{
        bits::{BitPacker, BitUnpacker},
        common::SeaError,
        file::SeaFileHeader,
    },
    decoder::SeaDecoder,
    encoder::{EncoderSettings, SeaEncoder},
};

const SAMPLE_RATE: u32 = 48_000;
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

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

#[test]
fn cbr_round_trip() {
    let settings = EncoderSettings::default();
    let mut encoder = SeaEncoder::new(1, SAMPLE_RATE, settings.clone()).unwrap();
    let frame = sine_frame(FRAME_SIZE, 1, 440.0);
    let mut encoded = BytesMut::new();
    encoder.encode_frame(frame, &mut encoded).unwrap();

    let header = header_from_encoder(
        1,
        settings.frames_per_chunk,
        SAMPLE_RATE,
        encoder.chunk_size(),
    );
    let mut decoder = SeaDecoder::new(header).unwrap();
    let mut decoded = [0_i16; FRAME_SIZE];
    decoder
        .decode_frame(encoded.as_ref(), &mut decoded)
        .unwrap();

    assert!(max_abs_diff(&frame, &decoded) <= 500);
    assert!(rms(&decoded) >= rms(&frame) * 0.8);
    assert_ne!(frame, decoded);
}

#[test]
fn vbr_round_trip() {
    let settings = EncoderSettings {
        vbr: true,
        residual_bits: 3.0,
        ..EncoderSettings::default()
    };
    let mut encoder = SeaEncoder::new(1, SAMPLE_RATE, settings.clone()).unwrap();
    let frame = sine_frame(FRAME_SIZE, 1, 440.0);
    let mut encoded = BytesMut::new();
    encoder.encode_frame(frame, &mut encoded).unwrap();

    let header = header_from_encoder(
        1,
        settings.frames_per_chunk,
        SAMPLE_RATE,
        encoder.chunk_size(),
    );
    let mut decoder = SeaDecoder::new(header).unwrap();
    let mut decoded = [0_i16; FRAME_SIZE];
    decoder
        .decode_frame(encoded.as_ref(), &mut decoded)
        .unwrap();

    assert!(max_abs_diff(&frame, &decoded) <= 500);
    assert!(rms(&decoded) >= rms(&frame) * 0.8);
    assert_ne!(frame, decoded);
}

#[test]
fn multi_channel_cbr_round_trip() {
    let settings = EncoderSettings {
        frames_per_chunk: (FRAME_SIZE / 2) as u16,
        ..EncoderSettings::default()
    };
    let mut encoder = SeaEncoder::new(2, SAMPLE_RATE, settings.clone()).unwrap();
    let frame = sine_frame(FRAME_SIZE / 2, 2, 440.0);
    let mut encoded = BytesMut::new();
    encoder.encode_frame(frame, &mut encoded).unwrap();

    let header = header_from_encoder(
        2,
        settings.frames_per_chunk,
        SAMPLE_RATE,
        encoder.chunk_size(),
    );
    let mut decoder = SeaDecoder::new(header).unwrap();
    let mut decoded = [0_i16; FRAME_SIZE];
    decoder
        .decode_frame(encoded.as_ref(), &mut decoded)
        .unwrap();

    assert!(max_abs_diff(&frame, &decoded) <= 500);

    let frame_left: Vec<i16> = frame.iter().step_by(2).copied().collect();
    let frame_right: Vec<i16> = frame.iter().skip(1).step_by(2).copied().collect();
    let decoded_left: Vec<i16> = decoded.iter().step_by(2).copied().collect();
    let decoded_right: Vec<i16> = decoded.iter().skip(1).step_by(2).copied().collect();

    assert!(max_abs_diff(&frame_left, &decoded_left) <= 500);
    assert!(max_abs_diff(&frame_right, &decoded_right) <= 500);
    assert_ne!(decoded_left, decoded_right);
}

#[test]
fn silence_round_trip() {
    let settings = EncoderSettings::default();
    let mut encoder = SeaEncoder::new(1, SAMPLE_RATE, settings.clone()).unwrap();
    let frame = [0_i16; FRAME_SIZE];
    let mut encoded = BytesMut::new();
    encoder.encode_frame(frame, &mut encoded).unwrap();

    let header = header_from_encoder(
        1,
        settings.frames_per_chunk,
        SAMPLE_RATE,
        encoder.chunk_size(),
    );
    let mut decoder = SeaDecoder::new(header).unwrap();
    let mut decoded = [1_i16; FRAME_SIZE];
    decoder
        .decode_frame(encoded.as_ref(), &mut decoded)
        .unwrap();

    assert_eq!(frame.len(), decoded.len());
    assert!(decoded.iter().all(|&sample| (sample as i32).abs() <= 500));

    let mut decoded_second = [2_i16; FRAME_SIZE];
    decoder
        .decode_frame(encoded.as_ref(), &mut decoded_second)
        .unwrap();
    assert!(
        decoded_second
            .iter()
            .all(|&sample| (sample as i32).abs() <= 500)
    );
}

#[test]
fn full_scale_round_trip() {
    let settings = EncoderSettings {
        residual_bits: 8.0,
        ..EncoderSettings::default()
    };
    let mut encoder = SeaEncoder::new(1, SAMPLE_RATE, settings.clone()).unwrap();
    let mut frame = [0_i16; FRAME_SIZE];
    for (i, sample) in frame.iter_mut().enumerate() {
        let t = i as f32 / SAMPLE_RATE as f32;
        *sample = ((2.0 * std::f32::consts::PI * 1_000.0 * t).sin() * i16::MAX as f32) as i16;
    }
    let mut encoded = BytesMut::new();
    encoder.encode_frame(frame, &mut encoded).unwrap();

    let header = header_from_encoder(
        1,
        settings.frames_per_chunk,
        SAMPLE_RATE,
        encoder.chunk_size(),
    );
    let mut decoder = SeaDecoder::new(header).unwrap();
    let mut decoded = [0_i16; FRAME_SIZE];
    decoder
        .decode_frame(encoded.as_ref(), &mut decoded)
        .unwrap();

    assert!(max_abs_diff(&frame, &decoded) <= 4_000);
}

#[test]
fn full_scale_round_trip_default_settings_tolerance() {
    let settings = EncoderSettings::default();
    let mut encoder = SeaEncoder::new(1, SAMPLE_RATE, settings.clone()).unwrap();
    let frame = [i16::MAX; FRAME_SIZE];
    let mut encoded = BytesMut::new();
    encoder.encode_frame(frame, &mut encoded).unwrap();

    let header = header_from_encoder(
        1,
        settings.frames_per_chunk,
        SAMPLE_RATE,
        encoder.chunk_size(),
    );
    let mut decoder = SeaDecoder::new(header).unwrap();
    let mut decoded = [0_i16; FRAME_SIZE];
    decoder
        .decode_frame(encoded.as_ref(), &mut decoded)
        .unwrap();

    assert!(max_abs_diff(&frame, &decoded) <= 20_000);
}

#[test]
fn encoder_chunk_size_stable_across_frames() {
    let settings = EncoderSettings::default();
    let mut encoder = SeaEncoder::new(1, SAMPLE_RATE, settings).unwrap();
    let frame_a = sine_frame(FRAME_SIZE, 1, 440.0);
    let frame_b = sine_frame(FRAME_SIZE, 1, 880.0);
    let mut encoded = BytesMut::with_capacity(4096);
    let mut previous_payload: Option<Vec<u8>> = None;

    let mut expected_chunk_size = 0_u16;
    for i in 0..100 {
        let frame = if i % 2 == 0 { frame_a } else { frame_b };
        encoder.encode_frame(frame, &mut encoded).unwrap();
        let chunk_size = encoder.chunk_size();
        if i == 0 {
            expected_chunk_size = chunk_size;
        }
        assert_eq!(expected_chunk_size, chunk_size);

        if let Some(previous) = &previous_payload {
            assert_ne!(previous.as_slice(), encoded.as_ref());
        }
        previous_payload = Some(encoded.to_vec());
    }
}

#[test]
fn decoder_overwrites_stale_output_across_distinct_frames() {
    let settings = EncoderSettings::default();
    let mut encoder = SeaEncoder::new(1, SAMPLE_RATE, settings.clone()).unwrap();
    let first_frame = sine_frame(FRAME_SIZE, 1, 440.0);
    let second_frame = sine_frame(FRAME_SIZE, 1, 880.0);
    let mut first_encoded = BytesMut::new();
    let mut second_encoded = BytesMut::new();
    encoder
        .encode_frame(first_frame, &mut first_encoded)
        .unwrap();
    encoder
        .encode_frame(second_frame, &mut second_encoded)
        .unwrap();

    let header = header_from_encoder(
        1,
        settings.frames_per_chunk,
        SAMPLE_RATE,
        encoder.chunk_size(),
    );
    let mut decoder = SeaDecoder::new(header).unwrap();
    let mut decoded = [i16::MIN; FRAME_SIZE];

    decoder
        .decode_frame(first_encoded.as_ref(), &mut decoded)
        .unwrap();
    assert_eq!(decoded.len(), FRAME_SIZE);
    assert!(max_abs_diff(&first_frame, &decoded) <= 500);
    assert!(!decoded.contains(&i16::MIN));

    decoded.fill(i16::MAX);
    decoder
        .decode_frame(second_encoded.as_ref(), &mut decoded)
        .unwrap();
    assert_eq!(decoded.len(), FRAME_SIZE);
    assert!(max_abs_diff(&second_frame, &decoded) <= 2_000);
    assert!(!decoded.contains(&i16::MAX));
}

#[test]
fn malformed_file_headers_are_rejected() {
    let too_short = [0_u8; 13];
    let bad_magic = [0_u8; 14];

    assert!(matches!(
        SeaFileHeader::from_frame(&too_short),
        Err(SeaError::InvalidFile)
    ));
    assert!(matches!(
        SeaFileHeader::from_frame(&bad_magic),
        Err(SeaError::InvalidFile)
    ));
}

#[test]
fn file_header_rejects_formats_outside_the_playback_range() {
    let header = |channels: u8, sample_rate: u32| {
        header_from_encoder(
            channels,
            FRAME_SIZE as u16 / channels as u16,
            sample_rate,
            960,
        )
    };

    for (channels, sample_rate) in [
        (1, 1),
        (1, 7),
        (1, 7_999),
        (1, 192_001),
        (1, u32::MAX),
        (10, 48_000),
        (240, 8_009),
    ] {
        let parsed = SeaFileHeader::from_frame(&header(channels, sample_rate).serialize());
        assert!(
            matches!(&parsed, Err(SeaError::InvalidFile)),
            "{channels} channels at {sample_rate} Hz must be rejected: {parsed:?}"
        );
    }

    for (channels, sample_rate) in [(1, 8_000), (2, 44_100), (8, 192_000)] {
        let parsed = SeaFileHeader::from_frame(&header(channels, sample_rate).serialize()).unwrap();
        assert_eq!(parsed.channels, channels);
        assert_eq!(parsed.sample_rate, sample_rate);
    }
}

/// The audio test decodes the local microphone at its own rate, which on some
/// interfaces is above the range accepted for files.
#[test]
fn live_stream_round_trips_above_the_file_rate_range() {
    const DEVICE_RATE: u32 = 384_000;
    let settings = EncoderSettings::default();
    let input = sine_frame(FRAME_SIZE, 1, 440.0);
    let mut encoder = SeaEncoder::new(1, DEVICE_RATE, settings.clone()).unwrap();
    let mut encoded = BytesMut::new();
    encoder.encode_frame(input, &mut encoded).unwrap();

    let header = header_from_encoder(
        1,
        settings.frames_per_chunk,
        DEVICE_RATE,
        encoder.chunk_size(),
    );
    let mut decoder = SeaDecoder::new(header).unwrap();
    let mut decoded = [0_i16; FRAME_SIZE];
    decoder.decode_frame(&encoded, &mut decoded).unwrap();

    assert!(max_abs_diff(&input, &decoded) <= 500);
}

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

fn encode_mono(settings: EncoderSettings) -> Vec<u8> {
    let mut encoded = BytesMut::new();
    SeaEncoder::new(1, SAMPLE_RATE, settings)
        .unwrap()
        .encode_frame(sine_frame(FRAME_SIZE, 1, 440.0), &mut encoded)
        .unwrap();
    encoded.to_vec()
}

/// Every other field stays valid, and the padding gives any layout enough bytes, so only
/// the check on the changed field can refuse the frame.
#[test]
fn a_frame_with_one_invalid_field_is_refused() {
    const TYPE: usize = 0;
    const SIZES: usize = 1;
    const PERIOD: usize = 2;
    for vbr in [false, true] {
        let mut frame = encode_mono(EncoderSettings {
            vbr,
            ..EncoderSettings::default()
        });
        frame.resize(1_200, 0);
        let decode_with = |field: usize, value: u8| {
            let mut frame = frame.clone();
            frame[field] = value;
            mono_decoder(1_200).decode_frame(&frame, &mut [0; FRAME_SIZE])
        };
        let sizes = |scale_factor_bits: u8, residual_size: u8| {
            decode_with(SIZES, scale_factor_bits << 4 | residual_size)
        };

        assert_eq!(decode_with(TYPE, frame[TYPE]), Ok(()));
        for chunk_type in [0, 3, 0xFF] {
            assert_eq!(decode_with(TYPE, chunk_type), Err(SeaError::InvalidFrame));
        }
        for bits in 0..=15 {
            let expected = if (1..=8).contains(&bits) {
                Ok(())
            } else {
                Err(SeaError::InvalidFrame)
            };
            assert_eq!(
                sizes(bits, 3),
                expected,
                "vbr {vbr}, {bits} scale factor bits"
            );
            if !vbr {
                assert_eq!(sizes(4, bits), expected, "{bits} residual bits");
            }
        }
        for (period, expected) in [
            (0, Err(SeaError::InvalidFrame)),
            (1, Ok(())),
            (7, Err(SeaError::InvalidFrame)),
            (240, Ok(())),
            (241, Err(SeaError::InvalidFrame)),
        ] {
            // Period 1 has 480 widths, and only a base of 2 keeps those of the padding valid.
            let mut frame = frame.clone();
            frame[SIZES] = 0x42;
            frame[PERIOD] = period;
            frame[20..].fill(0);
            let decoded = mono_decoder(1_200).decode_frame(&frame, &mut [0; FRAME_SIZE]);
            assert_eq!(decoded, expected, "vbr {vbr}, period {period}");
        }
    }
}

#[test]
fn a_frame_is_refused_when_it_is_cut_short_or_longer_than_announced() {
    for vbr in [false, true] {
        let frame = encode_mono(EncoderSettings {
            vbr,
            ..EncoderSettings::default()
        });
        let len = frame.len() as u16;

        for cut in 0..frame.len() {
            assert_eq!(
                mono_decoder(len).decode_frame(&frame[..cut], &mut [0; FRAME_SIZE]),
                Err(SeaError::InvalidFrame),
                "vbr {vbr}, {cut} of {len} bytes"
            );
        }
        assert_eq!(
            mono_decoder(len).decode_frame(&frame, &mut [0; FRAME_SIZE]),
            Ok(())
        );
        assert_eq!(
            mono_decoder(len - 1).decode_frame(&frame, &mut [0; FRAME_SIZE]),
            Err(SeaError::InvalidFrame)
        );
    }
}

/// The widths are stored relative to the header's residual size.
#[test]
fn a_vbr_frame_with_a_width_outside_one_to_eight_bits_is_refused() {
    const WIDTHS: std::ops::Range<usize> = 32..38;
    for (residual_size, relative_width, expected) in [
        (1, 0, Err(SeaError::InvalidFrame)),
        (1, 1, Ok(())),
        (2, 0, Ok(())),
        (6, 3, Ok(())),
        (7, 3, Err(SeaError::InvalidFrame)),
        (8, 1, Ok(())),
        (8, 2, Err(SeaError::InvalidFrame)),
    ] {
        let mut frame = encode_mono(EncoderSettings {
            vbr: true,
            ..EncoderSettings::default()
        });
        frame.resize(1_200, 0);
        frame[1] = 0x40 | residual_size;
        frame[WIDTHS].fill(relative_width * 0b0101_0101);
        assert_eq!(
            mono_decoder(1_200).decode_frame(&frame, &mut [0; FRAME_SIZE]),
            expected,
            "relative width {relative_width} to {residual_size} bits"
        );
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

#[test]
fn a_decoder_refuses_a_header_with_one_invalid_field() {
    let valid = header_from_encoder(1, FRAME_SIZE as u16, SAMPLE_RATE, 16);
    let refused = |change: fn(&mut SeaFileHeader)| {
        let mut header = valid.clone();
        change(&mut header);
        SeaDecoder::new(header).err()
    };

    assert_eq!(refused(|_| ()), None);
    assert_eq!(
        refused(|header| header.version = 2),
        Some(SeaError::UnsupportedVersion)
    );
    for change in [
        |header: &mut SeaFileHeader| header.chunk_size = 0,
        |header: &mut SeaFileHeader| header.chunk_size = 15,
        |header: &mut SeaFileHeader| header.sample_rate = 0,
        |header: &mut SeaFileHeader| header.channels = 0,
        |header: &mut SeaFileHeader| header.frames_per_chunk = 0,
        |header: &mut SeaFileHeader| header.frames_per_chunk = 240,
    ] {
        assert_eq!(refused(change), Some(SeaError::InvalidFile));
    }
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

#[test]
fn bitpacker_bitunpacker_round_trip() {
    for width in 1_u8..=8 {
        let max = (1_u16 << width) - 1;
        let values = [0_u8, (max / 2) as u8, max as u8, 1_u8, (max - 1) as u8];

        let mut packer = BitPacker::default();
        let mut packed = Vec::new();
        for value in values {
            packer.push_into(value as u32, width, &mut packed);
        }
        packer.finish_into(&mut packed);

        let mut unpacker = BitUnpacker::new_const_bits(width);
        unpacker.reset_const(width);
        unpacker.process_bytes(&packed);
        let unpacked = unpacker.finish();

        assert!(unpacked.len() >= values.len());
        assert_eq!(&unpacked[..values.len()], &values);
        assert!(unpacked[values.len()..].iter().all(|&value| value == 0));
    }
}

#[test]
fn invalid_frame_paths() {
    let header = SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: 128,
        frames_per_chunk: FRAME_SIZE as u16,
        sample_rate: SAMPLE_RATE,
    };
    let mut decoder = SeaDecoder::new(header).unwrap();
    let mut output = [0_i16; FRAME_SIZE];

    let too_short = [0_u8; 2];
    let invalid_chunk_type = [0xFF_u8, 0x11, 20, 0x5A];
    let invalid_scale_factor_bits = [0x01_u8, 0x01, 20, 0x5A];
    let truncated_payload_for_declared_size = [0x01_u8, 0x11, 3, 0x5A, 0x00, 0x00];
    let invalid_scale_factor_bits_nine = [0x01_u8, 0x91, 20, 0x5A];
    let invalid_chunk_type_zero = [0x00_u8, 0x11, 20, 0x5A];

    let res_short = decoder.decode_frame(&too_short, &mut output);
    let res_type = decoder.decode_frame(&invalid_chunk_type, &mut output);
    let res_sf = decoder.decode_frame(&invalid_scale_factor_bits, &mut output);
    let res_truncated = decoder.decode_frame(&truncated_payload_for_declared_size, &mut output);
    let res_sf_nine = decoder.decode_frame(&invalid_scale_factor_bits_nine, &mut output);
    let res_chunk_zero = decoder.decode_frame(&invalid_chunk_type_zero, &mut output);

    assert!(matches!(res_short, Err(SeaError::InvalidFrame)));
    assert!(matches!(res_type, Err(SeaError::InvalidFrame)));
    assert!(matches!(res_sf, Err(SeaError::InvalidFrame)));
    assert!(matches!(res_truncated, Err(SeaError::InvalidFrame)));
    assert!(matches!(res_sf_nine, Err(SeaError::InvalidFrame)));
    assert!(matches!(res_chunk_zero, Err(SeaError::InvalidFrame)));
}

#[test]
fn invalid_encoder_settings_are_rejected() {
    let invalid_scale_factor_bits = EncoderSettings {
        scale_factor_bits: 0,
        ..EncoderSettings::default()
    };
    let invalid_scale_factor_frames = EncoderSettings {
        scale_factor_frames: 0,
        ..EncoderSettings::default()
    };
    let invalid_chunk_divisibility = EncoderSettings {
        frames_per_chunk: 480,
        scale_factor_frames: 21,
        ..EncoderSettings::default()
    };
    let invalid_geometry = EncoderSettings {
        frames_per_chunk: 240,
        ..EncoderSettings::default()
    };
    let invalid_residual_bits_below_range = EncoderSettings {
        residual_bits: 0.9,
        ..EncoderSettings::default()
    };
    let invalid_residual_bits_above_range = EncoderSettings {
        residual_bits: 9.0,
        ..EncoderSettings::default()
    };
    let invalid_residual_bits_nan = EncoderSettings {
        residual_bits: f32::NAN,
        ..EncoderSettings::default()
    };
    let invalid_residual_bits_infinity = EncoderSettings {
        residual_bits: f32::INFINITY,
        ..EncoderSettings::default()
    };
    let invalid_residual_bits_negative_infinity = EncoderSettings {
        residual_bits: f32::NEG_INFINITY,
        ..EncoderSettings::default()
    };
    let invalid_scale_factor_bits_above_range = EncoderSettings {
        scale_factor_bits: 9,
        ..EncoderSettings::default()
    };

    let res_bits = SeaEncoder::new(1, SAMPLE_RATE, invalid_scale_factor_bits);
    let res_frames = SeaEncoder::new(1, SAMPLE_RATE, invalid_scale_factor_frames);
    let res_divisibility = SeaEncoder::new(1, SAMPLE_RATE, invalid_chunk_divisibility);
    let res_geometry = SeaEncoder::new(1, SAMPLE_RATE, invalid_geometry);
    let res_residual_below = SeaEncoder::new(1, SAMPLE_RATE, invalid_residual_bits_below_range);
    let res_residual_above = SeaEncoder::new(1, SAMPLE_RATE, invalid_residual_bits_above_range);
    let res_residual_nan = SeaEncoder::new(1, SAMPLE_RATE, invalid_residual_bits_nan);
    let res_residual_infinity = SeaEncoder::new(1, SAMPLE_RATE, invalid_residual_bits_infinity);
    let res_residual_negative_infinity =
        SeaEncoder::new(1, SAMPLE_RATE, invalid_residual_bits_negative_infinity);
    let res_scale_factor_above =
        SeaEncoder::new(1, SAMPLE_RATE, invalid_scale_factor_bits_above_range);
    let res_sample_rate_zero = SeaEncoder::new(1, 0, EncoderSettings::default());
    let res_channels_zero = SeaEncoder::new(0, SAMPLE_RATE, EncoderSettings::default());

    assert!(matches!(res_bits, Err(SeaError::InvalidParameters)));
    assert!(matches!(res_frames, Err(SeaError::InvalidParameters)));
    assert!(matches!(res_divisibility, Err(SeaError::InvalidParameters)));
    assert!(matches!(res_geometry, Err(SeaError::InvalidParameters)));
    assert!(matches!(
        res_residual_below,
        Err(SeaError::InvalidParameters)
    ));
    assert!(matches!(
        res_residual_above,
        Err(SeaError::InvalidParameters)
    ));
    assert!(matches!(res_residual_nan, Err(SeaError::InvalidParameters)));
    assert!(matches!(
        res_residual_infinity,
        Err(SeaError::InvalidParameters)
    ));
    assert!(matches!(
        res_residual_negative_infinity,
        Err(SeaError::InvalidParameters)
    ));
    assert!(matches!(
        res_scale_factor_above,
        Err(SeaError::InvalidParameters)
    ));
    assert!(matches!(
        res_sample_rate_zero,
        Err(SeaError::InvalidParameters)
    ));
    assert!(matches!(
        res_channels_zero,
        Err(SeaError::InvalidParameters)
    ));
}

/// Every accepted period length, including the short ones whose side data takes
/// most of the VBR bit budget.
#[test]
fn vbr_chunks_decode_for_every_accepted_period_and_channel_count() {
    let mut failures = Vec::new();
    for channels in [1_u8, 2, 3, 4, 5, 6, 8] {
        let frames_per_chunk = (FRAME_SIZE / channels as usize) as u16;
        let frame = sine_frame(frames_per_chunk as usize, channels as usize, 440.0);
        let periods =
            (1..=u8::MAX).filter(|&period| frames_per_chunk.is_multiple_of(period as u16));
        for scale_factor_frames in periods {
            for (residual_bits, vbr_residual_beam_width) in
                [(1.0, 0), (3.0, 0), (5.0, 0), (5.0, 2), (8.0, 0), (8.0, 2)]
            {
                let settings = EncoderSettings {
                    frames_per_chunk,
                    scale_factor_frames,
                    residual_bits,
                    vbr: true,
                    vbr_residual_beam_width,
                    ..EncoderSettings::default()
                };
                let round_trip = std::panic::catch_unwind(|| {
                    let mut encoder = SeaEncoder::new(channels, SAMPLE_RATE, settings).unwrap();
                    let mut encoded = BytesMut::new();
                    encoder.encode_frame(frame, &mut encoded).unwrap();
                    let header = header_from_encoder(
                        channels,
                        frames_per_chunk,
                        SAMPLE_RATE,
                        encoder.chunk_size(),
                    );
                    let mut decoded = [0_i16; FRAME_SIZE];
                    SeaDecoder::new(header)
                        .unwrap()
                        .decode_frame(&encoded, &mut decoded)
                        .map(|()| rms(&decoded))
                });
                if !matches!(round_trip, Ok(Ok(level)) if level > rms(&frame) * 0.5) {
                    failures.push((
                        channels,
                        scale_factor_frames,
                        residual_bits,
                        vbr_residual_beam_width,
                    ));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} settings (channels, period, bits, effort) do not round trip: {failures:?}",
        failures.len()
    );
}

#[test]
fn round_trip_fidelity_improves_with_residual_bits_cbr_and_vbr() {
    let residual_bits_values = [2.0_f32, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
    let frame = sine_frame(FRAME_SIZE, 1, 440.0);

    for vbr in [false, true] {
        let mut previous_max_abs_diff = i32::MAX;

        for residual_bits in residual_bits_values {
            let settings = EncoderSettings {
                vbr,
                residual_bits,
                ..EncoderSettings::default()
            };
            let mut encoder = SeaEncoder::new(1, SAMPLE_RATE, settings.clone()).unwrap();
            let mut encoded = BytesMut::new();
            encoder.encode_frame(frame, &mut encoded).unwrap();

            let header = header_from_encoder(
                1,
                settings.frames_per_chunk,
                SAMPLE_RATE,
                encoder.chunk_size(),
            );
            let mut decoder = SeaDecoder::new(header).unwrap();
            let mut decoded = [0_i16; FRAME_SIZE];
            decoder
                .decode_frame(encoded.as_ref(), &mut decoded)
                .unwrap();

            let current_max_abs_diff = max_abs_diff(&frame, &decoded);
            assert!(current_max_abs_diff <= previous_max_abs_diff);
            previous_max_abs_diff = current_max_abs_diff;
        }
    }
}
