use super::{assert_samples_close, make_i16_wav, make_wav_header, riff_chunk, riff_file};
use crate::error::{AudioFileError, Error};
use crate::player::sea::wav_to_sea;
use crate::player::source::{AudioFrameSource, open_frame_source};
use crate::player::wav::{AudioHeader, SampleConversion, WavFrameSource, unpack_wav_frame};
use cpal::SampleFormat;
use nnnoiseless::FRAME_SIZE;

#[test]
fn test_audio_header_parsing() {
    let header = make_wav_header(2, 44_100, 1, 16);

    let parsed = AudioHeader::try_from(&header[..]).unwrap();
    assert_eq!(parsed.format.channels(), 2);
    assert_eq!(parsed.format.sample_rate(), 44_100);
    assert!(matches!(parsed.sample_format, SampleFormat::I16));
}

#[test]
fn test_audio_header_too_short() {
    let short_header = [0u8; 20];
    assert!(AudioHeader::try_from(&short_header[..]).is_err());
}

#[test]
fn test_audio_header_rejects_invalid_wav_metadata() {
    let mut bad_riff = make_wav_header(1, 48_000, 1, 16);
    bad_riff[0..4].copy_from_slice(b"RIFX");

    let zero_channels = make_wav_header(0, 48_000, 1, 16);
    let zero_sample_rate = make_wav_header(1, 0, 1, 16);
    let unsupported_format = make_wav_header(1, 48_000, 2, 16);
    let unsupported_depth = make_wav_header(1, 48_000, 1, 24);

    assert!(matches!(
        AudioHeader::try_from(&bad_riff[..]),
        Err(Error::AudioFile(AudioFileError::InvalidSignature))
    ));
    assert!(matches!(
        AudioHeader::try_from(&zero_channels[..]),
        Err(Error::AudioFile(AudioFileError::ZeroChannels))
    ));
    assert!(matches!(
        AudioHeader::try_from(&zero_sample_rate[..]),
        Err(Error::AudioFile(AudioFileError::ZeroSampleRate))
    ));
    assert!(matches!(
        AudioHeader::try_from(&unsupported_format[..]),
        Err(Error::AudioFile(AudioFileError::UnsupportedSampleFormat {
            audio_format: 2,
            bits_per_sample: 16
        }))
    ));
    assert!(matches!(
        AudioHeader::try_from(&unsupported_depth[..]),
        Err(Error::AudioFile(AudioFileError::UnsupportedSampleFormat {
            audio_format: 1,
            bits_per_sample: 24
        }))
    ));
}

/// Seven channels do not divide the 480-sample buffer, so a chunk that ends
/// inside a frame would shift every later sample to another channel.
#[test]
fn seven_channel_wav_keeps_channels_in_place() {
    const CHANNELS: usize = 7;
    const FRAMES: usize = 200;
    let samples: Vec<i16> = (0..FRAMES)
        .flat_map(|_| (1..=CHANNELS as i16).map(|channel| channel * 1_000))
        .collect();
    let mut source = open_frame_source(make_i16_wav(7, 48_000, &samples)).unwrap();

    let mut played = Vec::new();
    let mut buffer = vec![0_f32; FRAME_SIZE];
    while let Some(frames) = source.next_frame(&mut buffer).unwrap() {
        played.extend_from_slice(&buffer[..frames * CHANNELS]);
    }

    let expected: Vec<f32> = samples.iter().map(|&s| f32::from_i16_sample(s)).collect();
    assert_samples_close(&played, &expected);
}

#[test]
fn test_sample_conversion_i16_from_u8() {
    assert_eq!(i16::from_u8_sample(128), 0);
    assert_eq!(i16::from_u8_sample(0), -32768);
    assert_eq!(i16::from_u8_sample(255), 32512);
}

#[test]
fn test_sample_conversion_i16_from_i16() {
    assert_eq!(i16::from_i16_sample(0), 0);
    assert_eq!(i16::from_i16_sample(i16::MAX), i16::MAX);
    assert_eq!(i16::from_i16_sample(i16::MIN), i16::MIN);
}

#[test]
fn test_sample_conversion_i16_from_i32() {
    assert_eq!(i16::from_i32_sample(i32::MAX), i16::MAX);
    assert_eq!(i16::from_i32_sample(i32::MIN), i16::MIN);
    assert_eq!(i16::from_i32_sample(0), 0);
}

#[test]
fn test_sample_conversion_i16_from_f32() {
    assert_eq!(i16::from_f32_sample(1.0), i16::MAX);
    assert_eq!(i16::from_f32_sample(-1.0), -i16::MAX);
    assert_eq!(i16::from_f32_sample(0.0), 0);
    assert_eq!(i16::from_f32_sample(2.0), i16::MAX);
    assert_eq!(i16::from_f32_sample(-2.0), i16::MIN);
}

#[test]
fn test_sample_conversion_f32_from_u8() {
    assert!((f32::from_u8_sample(0) - (-1.0)).abs() < 0.01);
    assert!((f32::from_u8_sample(255) - 1.0).abs() < 0.01);
    assert!(f32::from_u8_sample(128).abs() < 0.01);
}

#[test]
fn test_sample_conversion_f32_from_i16() {
    assert!((f32::from_i16_sample(i16::MAX) - 1.0).abs() < 0.001);
    assert!(f32::from_i16_sample(i16::MIN) < -0.99);
    assert!((f32::from_i16_sample(0)).abs() < 0.001);
}

#[test]
fn test_sample_conversion_f32_from_i32() {
    assert!((f32::from_i32_sample(i32::MAX) - 1.0).abs() < 0.001);
    assert!((f32::from_i32_sample(0)).abs() < 0.001);
}

#[test]
fn test_sample_conversion_f32_from_f32() {
    assert_eq!(f32::from_f32_sample(0.5), 0.5);
    assert_eq!(f32::from_f32_sample(-0.5), -0.5);
    assert_eq!(f32::from_f32_sample(1.0), 1.0);
}

#[test]
fn test_sample_conversion_f32_from_f64() {
    assert!((f32::from_f64_sample(0.5_f64) - 0.5).abs() < 0.001);
    assert!((f32::from_f64_sample(-0.5_f64) - (-0.5)).abs() < 0.001);
}

#[test]
fn test_unpack_wav_frame_u8_mono() {
    let chunk = vec![64_u8, 128, 192];
    let mut output = vec![0.0_f32; 3];

    let frames = unpack_wav_frame(&chunk, SampleFormat::U8, 1, &mut output).unwrap();

    assert_eq!(frames, 3);
    assert_samples_close(&output, &[-0.4980392, 0.00392163, 0.5058824]);
}

#[test]
fn test_unpack_wav_frame_u8_stereo() {
    let chunk = vec![64_u8, 192, 128, 255];
    let mut output = vec![0.0_f32; 4];

    let frames = unpack_wav_frame(&chunk, SampleFormat::U8, 2, &mut output).unwrap();

    assert_eq!(frames, 2);
    assert_samples_close(&output, &[-0.4980392, 0.5058824, 0.00392163, 1.0]);
}

#[test]
fn test_unpack_wav_frame_i16_mono() {
    let mut chunk = Vec::new();
    chunk.extend_from_slice(&1000_i16.to_le_bytes());
    chunk.extend_from_slice(&(-1000_i16).to_le_bytes());

    let mut output = vec![0.0_f32; 2];
    let frames = unpack_wav_frame(&chunk, SampleFormat::I16, 1, &mut output).unwrap();

    assert_eq!(frames, 2);
    assert_samples_close(
        &output,
        &[1000.0 / i16::MAX as f32, -1000.0 / i16::MAX as f32],
    );
}

#[test]
fn test_unpack_wav_frame_i16_stereo() {
    let mut chunk = Vec::new();
    chunk.extend_from_slice(&10000_i16.to_le_bytes()); // L1
    chunk.extend_from_slice(&(-10000_i16).to_le_bytes()); // R1
    chunk.extend_from_slice(&5000_i16.to_le_bytes()); // L2
    chunk.extend_from_slice(&(-5000_i16).to_le_bytes()); // R2

    let mut output = vec![0.0_f32; 4];
    let frames = unpack_wav_frame(&chunk, SampleFormat::I16, 2, &mut output).unwrap();

    assert_eq!(frames, 2);
    assert_samples_close(
        &output,
        &[
            10000.0 / i16::MAX as f32,
            -10000.0 / i16::MAX as f32,
            5000.0 / i16::MAX as f32,
            -5000.0 / i16::MAX as f32,
        ],
    );
}

#[test]
fn test_unpack_wav_frame_i32_mono() {
    let mut chunk = Vec::new();
    chunk.extend_from_slice(&(i32::MAX / 2).to_le_bytes());

    let mut output = vec![0.0_f32; 1];
    let frames = unpack_wav_frame(&chunk, SampleFormat::I32, 1, &mut output).unwrap();

    assert_eq!(frames, 1);
    assert!((output[0] - 0.5).abs() < 0.01);
}

#[test]
fn test_unpack_wav_frame_f32_stereo() {
    let mut chunk = Vec::new();
    chunk.extend_from_slice(&0.75_f32.to_le_bytes()); // L1
    chunk.extend_from_slice(&(-0.25_f32).to_le_bytes()); // R1

    let mut output = vec![0.0_f32; 2];
    let frames = unpack_wav_frame(&chunk, SampleFormat::F32, 2, &mut output).unwrap();

    assert_eq!(frames, 1);
    assert!((output[0] - 0.75).abs() < 0.001);
    assert!((output[1] - (-0.25)).abs() < 0.001);
}

#[test]
fn test_unpack_wav_frame_f64_mono() {
    let mut chunk = Vec::new();
    chunk.extend_from_slice(&0.333_f64.to_le_bytes());

    let mut output = vec![0.0_f32; 1];
    let frames = unpack_wav_frame(&chunk, SampleFormat::F64, 1, &mut output).unwrap();

    assert_eq!(frames, 1);
    assert!((output[0] - 0.333).abs() < 0.001);
}

/// Each sample type at zero, near its ends and, for floats, past them.
#[test]
fn every_wav_sample_type_converts_to_the_range_of_the_target() {
    fn unpack<T: SampleConversion + Clone>(format: SampleFormat, bytes: &[u8]) -> Vec<T> {
        let count = bytes.len() / format.sample_size();
        let mut output = vec![T::from_f32_sample(1.0); count];
        assert_eq!(
            unpack_wav_frame(bytes, format, 1, &mut output).unwrap(),
            count
        );
        output
    }
    let f32_bytes = [0.0, 1.0, -1.0, 0.5, 2.0, -2.0, f32::NAN].map(f32::to_le_bytes);
    let f64_bytes = [0.0, 1.0, -1.0, 0.5, 2.0, -2.0, f64::NAN].map(f64::to_le_bytes);
    let i32_bytes = [0, i32::MAX, i32::MIN, 1 << 30, 65_535, -1].map(i32::to_le_bytes);
    let i16_bytes = [0, i16::MAX, i16::MIN, 1 << 14].map(i16::to_le_bytes);

    for (format, bytes, expected) in [
        (
            SampleFormat::U8,
            &[128, 255, 0, 192][..],
            &[0, 32_512, -32_768, 16_384][..],
        ),
        (
            SampleFormat::I16,
            i16_bytes.as_flattened(),
            &[0, 32_767, -32_768, 16_384],
        ),
        (
            SampleFormat::I32,
            i32_bytes.as_flattened(),
            &[0, 32_767, -32_768, 16_384, 0, -1],
        ),
        (
            SampleFormat::F32,
            f32_bytes.as_flattened(),
            &[0, 32_767, -32_767, 16_383, 32_767, -32_768, 0],
        ),
        (
            SampleFormat::F64,
            f64_bytes.as_flattened(),
            &[0, 32_767, -32_767, 16_383, 32_767, -32_768, 0],
        ),
    ] {
        assert_eq!(unpack::<i16>(format, bytes), expected, "{format} to i16");
    }
    for (format, bytes, expected) in [
        (
            SampleFormat::U8,
            &[128, 255, 0, 192][..],
            &[0.0, 1.0, -1.0, 0.5][..],
        ),
        (
            SampleFormat::I16,
            i16_bytes.as_flattened(),
            &[0.0, 1.0, -1.0, 0.5],
        ),
        (
            SampleFormat::I32,
            i32_bytes.as_flattened(),
            &[0.0, 1.0, -1.0, 0.5, 0.0, 0.0],
        ),
        // The volume step limits floats and silences NaN.
        (
            SampleFormat::F32,
            &f32_bytes.as_flattened()[..24],
            &[0.0, 1.0, -1.0, 0.5, 2.0, -2.0],
        ),
        (
            SampleFormat::F64,
            &f64_bytes.as_flattened()[..48],
            &[0.0, 1.0, -1.0, 0.5, 2.0, -2.0],
        ),
    ] {
        let converted = unpack::<f32>(format, bytes);
        assert_eq!(converted.len(), expected.len());
        for (converted, expected) in converted.iter().zip(expected) {
            // Half a step of the 8-bit format.
            let close = (converted - expected).abs() <= 1.0 / 128.0;
            assert!(close, "{format} to f32: {converted}, not {expected}");
        }
    }
}

#[test]
fn test_unpack_wav_frame_surround_51() {
    // 5.1 surround (6 channels) with I16 samples
    let channels = 6;
    let mut chunk = Vec::new();
    for i in 0..channels {
        chunk.extend_from_slice(&((i as i16 + 1) * 1000).to_le_bytes());
    }

    let mut output = vec![0.0_f32; channels];
    let frames = unpack_wav_frame(&chunk, SampleFormat::I16, channels, &mut output).unwrap();

    assert_eq!(frames, 1);
    for (i, sample) in output.iter().enumerate() {
        let expected = (i as i16 + 1) * 1000;
        let expected_f32 = expected as f32 / i16::MAX as f32;
        assert!((*sample - expected_f32).abs() < 0.001);
    }
}

#[test]
fn test_unpack_wav_frame_empty_chunk() {
    let chunk: Vec<u8> = Vec::new();
    let mut output = vec![1.0_f32, 1.0];

    let frames = unpack_wav_frame(&chunk, SampleFormat::I16, 2, &mut output).unwrap();

    assert_eq!(frames, 0);
    assert_eq!(output, vec![0.0, 0.0]);
}

#[test]
fn test_unpack_wav_frame_partial_frame() {
    // Stereo I16 requires 4 bytes per frame, provide only 3
    let chunk = vec![0_u8, 0, 0];

    let mut output = vec![1.0_f32, 1.0];
    let frames = unpack_wav_frame(&chunk, SampleFormat::I16, 2, &mut output).unwrap();

    assert_eq!(frames, 0);
    assert_eq!(output, vec![0.0, 0.0]);
}

#[test]
fn test_unpack_wav_frame_to_i16() {
    let mut chunk = Vec::new();
    chunk.extend_from_slice(&i16::MAX.to_le_bytes()); // L1
    chunk.extend_from_slice(&i16::MIN.to_le_bytes()); // R1

    let mut output = vec![0_i16; 2];
    let frames = unpack_wav_frame(&chunk, SampleFormat::I16, 2, &mut output).unwrap();

    assert_eq!(frames, 1);
    assert_eq!(output, vec![i16::MAX, i16::MIN]);
}

#[test]
fn test_unpack_wav_frame_u8_to_i16() {
    let chunk = vec![0_u8, 128, 255]; // Min, center, max

    let mut output = vec![0_i16; 3];
    let frames = unpack_wav_frame(&chunk, SampleFormat::U8, 1, &mut output).unwrap();

    assert_eq!(frames, 3);
    assert_eq!(output[0], -32768);
    assert_eq!(output[1], 0);
    assert_eq!(output[2], 32512);
}

#[test]
fn test_unpack_wav_frame_f32_to_i16() {
    let mut chunk = Vec::new();
    chunk.extend_from_slice(&1.0_f32.to_le_bytes());
    chunk.extend_from_slice(&0.0_f32.to_le_bytes());
    chunk.extend_from_slice(&(-1.0_f32).to_le_bytes());

    let mut output = vec![0_i16; 3];
    let frames = unpack_wav_frame(&chunk, SampleFormat::F32, 1, &mut output).unwrap();

    assert_eq!(frames, 3);
    assert_eq!(output[0], i16::MAX);
    assert_eq!(output[1], 0);
    assert_eq!(output[2], -i16::MAX);
}

#[test]
fn test_wav_frame_source_next_frame_and_eos() {
    // 2 frames, stereo I16: [L1, R1, L2, R2]
    let bytes = make_i16_wav(2, 48_000, &[1000, -1000, 2000, -2000]);
    let header = AudioHeader::try_from(&bytes[..]).unwrap();
    let mut src = WavFrameSource::new(bytes, header);
    let mut out = vec![0.0_f32; FRAME_SIZE];

    assert_eq!(src.format().channels(), 2);
    assert_eq!(src.total_frame_count(), 2);

    let frames = src.next_frame(&mut out).unwrap().unwrap();
    assert_eq!(frames, 2);
    assert_samples_close(
        &out[..4],
        &[
            1000.0 / i16::MAX as f32,
            -1000.0 / i16::MAX as f32,
            2000.0 / i16::MAX as f32,
            -2000.0 / i16::MAX as f32,
        ],
    );

    let next = src.next_frame(&mut out).unwrap();
    assert!(next.is_none());
}

/// Common encoders write other chunks around the samples, and a longer `fmt `
/// chunk with a `fact` chunk for float samples.
#[tokio::test]
async fn wav_samples_are_read_from_the_data_chunk_only() {
    fn played(bytes: Vec<u8>) -> Vec<f32> {
        let mut source = open_frame_source(bytes).unwrap();
        let mut samples = Vec::new();
        let mut frame = [0_f32; FRAME_SIZE];
        while let Some(frames) = source.next_frame(&mut frame).unwrap() {
            samples.extend_from_slice(&frame[..frames]);
        }
        assert_eq!(source.total_frame_count(), samples.len());
        samples
    }

    let tone = |index: usize| (index as f32 * 0.06).sin() * 0.5;
    let int_data: Vec<u8> = (0..1_000)
        .flat_map(|index| ((tone(index) * 32_767.0) as i16).to_le_bytes())
        .collect();
    let float_data: Vec<u8> = (0..1_000)
        .flat_map(|index| tone(index).to_le_bytes())
        .collect();
    let list = riff_chunk(b"LIST", b"INFOISFT\x0e\0\0\0Lavf61.7.100\0\0");

    for (audio_format, bits, data) in [(1, 16, int_data), (3, 32, float_data)] {
        let header = make_wav_header(1, 48_000, audio_format, bits);
        let format = riff_chunk(b"fmt ", &header[20..36]);
        let long_format = riff_chunk(b"fmt ", &[&header[20..36], &[0, 0]].concat());
        let samples = riff_chunk(b"data", &data);
        let with_length = |length: u32| {
            let mut samples = samples.clone();
            samples[4..8].copy_from_slice(&length.to_le_bytes());
            samples
        };
        // The subformat is the format code and the rest of a fixed GUID.
        let mut extensible = [&0xFFFE_u16.to_le_bytes(), &header[22..36]].concat();
        extensible.extend_from_slice(&[22, 0, bits as u8, 0, 4, 0, 0, 0]);
        extensible.extend_from_slice(&audio_format.to_le_bytes());
        extensible.extend([0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71]);
        let extensible = riff_chunk(b"fmt ", &extensible);

        let plain = riff_file(&[format.clone(), samples.clone()]);
        let expected = played(plain.clone());
        assert_eq!(expected.len(), 1_000);
        assert!((expected[26] - tone(26)).abs() < 1e-4);
        let expected_sea = wav_to_sea(plain, 5.0).await.unwrap();

        for (name, chunks) in [
            (
                "a list before",
                vec![format.clone(), list.clone(), samples.clone()],
            ),
            (
                "a list after",
                vec![format.clone(), samples.clone(), list.clone()],
            ),
            (
                "an odd chunk before",
                vec![
                    format.clone(),
                    riff_chunk(b"JUNK", &[7; 33]),
                    samples.clone(),
                ],
            ),
            (
                "a chunk before the format",
                vec![
                    riff_chunk(b"JUNK", &[7; 28]),
                    format.clone(),
                    samples.clone(),
                ],
            ),
            (
                "a long format and a fact",
                vec![
                    long_format,
                    riff_chunk(b"fact", &1_000_u32.to_le_bytes()),
                    samples.clone(),
                ],
            ),
            (
                "an unknown length",
                vec![format.clone(), with_length(u32::MAX)],
            ),
            ("no length", vec![format.clone(), with_length(0)]),
            ("an extensible format", vec![extensible, samples.clone()]),
        ] {
            let file = riff_file(&chunks);
            assert!(
                played(file.clone()) == expected,
                "{bits} bits, {name}: played"
            );
            assert!(
                wav_to_sea(file, 5.0).await.unwrap() == expected_sea,
                "{bits} bits, {name}: converted"
            );
        }
    }
}

#[test]
fn a_wav_that_ends_inside_a_sample_plays_the_samples_before_it() {
    let mut wav = make_i16_wav(1, 48_000, &[16_384; FRAME_SIZE]);
    wav.push(0x40);
    wav[40..44].copy_from_slice(&(2 * FRAME_SIZE as u32 + 1).to_le_bytes());
    let mut source = open_frame_source(wav).unwrap();
    let mut frame = [0.0; FRAME_SIZE];

    assert_eq!(source.total_frame_count(), FRAME_SIZE);
    assert_eq!(source.next_frame(&mut frame).unwrap(), Some(FRAME_SIZE));
    assert_eq!(source.next_frame(&mut frame).unwrap(), None);
}

#[tokio::test]
async fn wav_files_without_a_usable_chunk_are_rejected() {
    let header = make_wav_header(1, 48_000, 1, 16);
    let format = riff_chunk(b"fmt ", &header[20..36]);
    let samples = riff_chunk(b"data", &[1; 960]);
    let mut endless = riff_chunk(b"JUNK", &[7; 32]);
    endless[4..8].copy_from_slice(&u32::MAX.to_le_bytes());

    for (name, chunks) in [
        (
            "no samples",
            vec![format.clone(), riff_chunk(b"JUNK", &[7; 32])],
        ),
        ("no format", vec![samples.clone()]),
        (
            "the format after the samples",
            vec![samples.clone(), format.clone()],
        ),
        (
            "a short format",
            vec![riff_chunk(b"fmt ", &header[20..34]), samples.clone()],
        ),
        (
            "an extensible format without a subformat",
            vec![
                riff_chunk(b"fmt ", &[&[0xFE, 0xFF], &header[22..36]].concat()),
                samples.clone(),
            ],
        ),
        ("a chunk past the end", vec![format, endless, samples]),
    ] {
        let file = riff_file(&chunks);
        assert!(open_frame_source(file.clone()).is_err(), "{name}: played");
        assert!(wav_to_sea(file, 5.0).await.is_err(), "{name}: converted");
    }
}
