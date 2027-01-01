use super::{make_i16_wav, make_sea, make_wav_header, riff_chunk, riff_file};
use crate::error::{AudioFileError, Error};
use crate::format::AudioFormat;
use crate::player::sea::{
    DecodedFrameSource, check_sea_file, downmix_interleaved_to_mono, validate_sea_frame_count,
    wav_to_sea,
};
use crate::player::source::{AudioFrameSource, open_frame_source};
use crate::sea::codec::file::SeaFileHeader;
use crate::sea::decoder::SeaDecoder;
use nnnoiseless::FRAME_SIZE;

fn assert_i16_close(actual: i16, expected: i16, tolerance: i16) {
    let diff = (actual as i32 - expected as i32).abs();
    assert!(
        diff <= tolerance as i32,
        "expected {expected}, got {actual}, diff {diff}"
    );
}

#[test]
fn sea_decode_rejects_frame_counts_above_memory_limit() {
    // One minute at 48 kHz.
    const LIMIT: usize = 6_000;
    assert!(validate_sea_frame_count(LIMIT).is_ok());
    assert!(matches!(
        validate_sea_frame_count(LIMIT + 1),
        Err(Error::AudioFile(AudioFileError::TooLarge { .. }))
    ));
}

/// Two chunks and a part of a third. The rest of the last chunk must be silent, not what
/// the chunk before left behind.
#[tokio::test]
async fn a_converted_wav_holds_the_mean_of_its_channels_for_every_format() {
    const FRAMES: usize = 1_100;
    let left = |index: usize| (index as f64 * 0.06).sin() * 0.5;
    let right = |index: usize| (index as f64 * 0.06).sin() * 0.1;
    let samples = || (0..FRAMES).flat_map(|index| [left(index), right(index)]);
    let i16_data: Vec<u8> = samples()
        .flat_map(|sample| ((sample * 32_767.0) as i16).to_le_bytes())
        .collect();
    let i32_data: Vec<u8> = samples()
        .flat_map(|sample| ((sample * 2_147_483_647.0) as i32).to_le_bytes())
        .collect();

    for (audio_format, bits, data) in [
        (
            1,
            8,
            samples()
                .map(|sample| (sample * 127.0 + 128.0) as u8)
                .collect(),
        ),
        (1, 16, i16_data),
        (1, 32, i32_data),
        (
            3,
            32,
            samples()
                .flat_map(|sample| (sample as f32).to_le_bytes())
                .collect(),
        ),
        (3, 64, samples().flat_map(f64::to_le_bytes).collect()),
    ] {
        let header = make_wav_header(2, 48_000, audio_format, bits);
        let format = riff_chunk(b"fmt ", &header[20..36]);
        let wav = riff_file(&[format, riff_chunk(b"data", &data)]);

        let sea = wav_to_sea(wav, 8.0).await.unwrap();

        assert_eq!(sea[14], 2, "the chunks have a variable bit rate");
        let mut source = open_frame_source(sea).unwrap();
        assert_eq!(source.total_frame_count(), 3 * FRAME_SIZE);
        let mut converted = Vec::new();
        let mut frame = [0.0; FRAME_SIZE];
        while source.next_frame(&mut frame).unwrap().is_some() {
            converted.extend_from_slice(&frame);
        }
        for (index, &sample) in converted.iter().enumerate() {
            let expected = if index < FRAMES {
                ((left(index) + right(index)) / 2.0) as f32
            } else {
                0.0
            };
            assert!(
                (sample - expected).abs() < 0.02,
                "format {audio_format} with {bits} bits, sample {index}: {sample}, not {expected}"
            );
        }
    }
}

#[test]
fn a_sea_file_is_checked_as_a_whole() {
    let file = make_sea(1, 48_000, 3);
    assert!(check_sea_file(&file).is_ok());
    assert!(matches!(
        check_sea_file(&file[..14]),
        Err(Error::AudioFile(AudioFileError::NoAudio))
    ));
    assert!(matches!(
        check_sea_file(&file[..file.len() - 1]),
        Err(Error::AudioFile(AudioFileError::Codec(_)))
    ));
}

#[test]
fn test_decoded_frame_source_next_frame_and_eos() {
    let mut frame = [0_i16; FRAME_SIZE];
    for (i, sample) in frame.iter_mut().enumerate() {
        *sample = if i % 2 == 0 { i as i16 } else { -(i as i16) };
    }

    let mut src = DecodedFrameSource::new(vec![frame], AudioFormat::new(2, 48_000).unwrap());
    let mut out = vec![0.0_f32; FRAME_SIZE];

    assert_eq!(src.format().channels(), 2);
    assert_eq!(src.total_frame_count(), FRAME_SIZE / 2);

    let frames = src.next_frame(&mut out).unwrap().unwrap();
    assert_eq!(frames, FRAME_SIZE / 2);

    let scale = 1_f32 / i16::MAX as f32;
    assert!(out[0].abs() < 1e-6);
    assert!((out[1] + scale).abs() < 1e-6);
    assert!((out[2] - (2_f32 * scale)).abs() < 1e-6);
    assert!((out[3] - (-3_f32 * scale)).abs() < 1e-6);

    let next = src.next_frame(&mut out).unwrap();
    assert!(next.is_none());
}

#[test]
fn test_downmix_interleaved_stereo_math() {
    let input = [1200_i16, -200_i16, 3000_i16, 1000_i16];
    let mut output = [0_i16; FRAME_SIZE];

    downmix_interleaved_to_mono(&input, 2, 2, &mut output);

    assert_eq!(output[0], 500);
    assert_eq!(output[1], 2000);
}

#[test]
fn test_downmix_interleaved_multichannel_math() {
    let input = [
        300_i16, 600_i16, 900_i16, 1200_i16, -400_i16, -800_i16, -1200_i16, -1600_i16,
    ];
    let mut output = [0_i16; FRAME_SIZE];

    downmix_interleaved_to_mono(&input, 4, 2, &mut output);

    assert_eq!(output[0], 750);
    assert_eq!(output[1], -1000);
}

#[tokio::test]
async fn wav_to_sea_rejects_unsupported_channel_count() {
    let result = wav_to_sea(make_wav_header(u16::MAX, 48_000, 1, 16), 5.0).await;

    assert!(
        matches!(
            result,
            Err(Error::AudioFile(AudioFileError::UnsupportedFormat {
                channels: u16::MAX,
                sample_rate: 48_000
            }))
        ),
        "65,535 channels must be rejected: {result:?}"
    );
}

#[tokio::test]
async fn test_wav_to_sea_produces_decodable_downmixed_padded_frame() {
    let wav = make_i16_wav(2, 48_000, &[10_000, -2_000, 3_000, 1_000, -4_000, -8_000]);

    let sea = wav_to_sea(wav, 8.0).await.unwrap();
    let header = SeaFileHeader::from_frame(&sea[..14]).unwrap();
    assert_eq!(header.channels, 1);
    assert_eq!(header.sample_rate, 48_000);
    assert_eq!(header.frames_per_chunk, FRAME_SIZE as u16);
    assert!(header.chunk_size > 0);
    let chunk_size = header.chunk_size as usize;

    let mut decoder = SeaDecoder::new(header).unwrap();
    let mut decoded = [0_i16; FRAME_SIZE];
    decoder
        .decode_frame(&sea[14..14 + chunk_size], &mut decoded)
        .unwrap();

    assert_i16_close(decoded[0], 4_000, 750);
    assert_i16_close(decoded[1], 2_000, 750);
    assert_i16_close(decoded[2], -6_000, 750);

    let padded_tail = &decoded[10..];
    let tail_rms = (padded_tail
        .iter()
        .map(|&sample| f64::from(sample).powi(2))
        .sum::<f64>()
        / padded_tail.len() as f64)
        .sqrt();
    assert!(
        tail_rms < 200.0,
        "padded tail should be near silence, got RMS {tail_rms}"
    );
}
