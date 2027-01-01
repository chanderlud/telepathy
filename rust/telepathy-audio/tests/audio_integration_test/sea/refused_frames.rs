use super::{SAMPLE_RATE, header_from_encoder, mono_decoder, sine_frame};
use bytes::BytesMut;
use nnnoiseless::FRAME_SIZE;
use telepathy_audio::sea::codec::SeaError;
use telepathy_audio::sea::codec::file::SeaFileHeader;
use telepathy_audio::sea::decoder::SeaDecoder;
use telepathy_audio::sea::encoder::{EncoderSettings, SeaEncoder};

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
