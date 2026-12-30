use super::{SAMPLE_RATE, header_from_encoder, max_abs_diff, mean_abs_error, rms, sine_frame};
use bytes::BytesMut;
use nnnoiseless::FRAME_SIZE;
use telepathy_audio::sea::codec::file::{SeaFile, SeaFileHeader};
use telepathy_audio::sea::decoder::SeaDecoder;
use telepathy_audio::sea::encoder::{EncoderSettings, SeaEncoder};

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

fn synthetic_frame() -> [i16; 480] {
    let mut frame = [0i16; 480];
    for (i, sample) in frame.iter_mut().enumerate() {
        let a = ((i as i32 * 61) % 1800) - 900;
        let b = ((i as i32 * 17) % 300) - 150;
        *sample = (a * 14 + b * 7) as i16;
    }
    frame
}

#[test]
fn cbr_end_to_end_frame_round_trip() {
    let header = SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: 0,
        frames_per_chunk: 480,
        sample_rate: 16_000,
    };
    let settings = EncoderSettings::default();
    let input = synthetic_frame();

    let mut encoder_file = SeaFile::new(header, &settings).unwrap();
    let mut encoded_frame = Vec::new();
    encoder_file.make_chunk(&input, &mut encoded_frame).unwrap();

    let mut decoder_file = SeaFile::new_for_decoding(encoder_file.header.clone()).unwrap();
    let mut decoded = [0i16; 480];
    decoder_file
        .samples_from_frame(&encoded_frame, &mut decoded)
        .unwrap();

    let mae = input
        .iter()
        .zip(decoded.iter())
        .map(|(a, b)| (*a as i32 - *b as i32).unsigned_abs() as u64)
        .sum::<u64>()
        / input.len() as u64;
    assert!(mae <= 2500, "mae too high: {mae}");
}

#[test]
fn cbr_chunk_encode_decode_within_error_bounds() {
    fn synthetic_frame() -> [i16; 480] {
        let mut frame = [0i16; 480];
        for (i, sample) in frame.iter_mut().enumerate() {
            let a = ((i as i32 * 97) % 2000) - 1000;
            let b = ((i as i32 * 31) % 400) - 200;
            *sample = (a * 12 + b * 6) as i16;
        }
        frame
    }

    let header = SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: 0,
        frames_per_chunk: 480,
        sample_rate: 16_000,
    };
    let settings = EncoderSettings::default();
    let input = synthetic_frame();

    let mut file = SeaFile::new(header, &settings).unwrap();
    let mut encoded = Vec::new();
    file.make_chunk(&input, &mut encoded).unwrap();

    let mut decoder_file = SeaFile::new_for_decoding(file.header.clone()).unwrap();
    let mut decoded = [0i16; 480];
    decoder_file
        .samples_from_frame(&encoded, &mut decoded)
        .unwrap();

    let mae = mean_abs_error(&input, &decoded);
    assert!(mae <= 2500, "mae too high: {mae}");
}
