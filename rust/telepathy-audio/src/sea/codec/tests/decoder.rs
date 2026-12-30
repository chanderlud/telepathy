use super::parse_chunk;
use crate::sea::codec::decoder::Decoder;
use crate::sea::codec::error::SeaError;
use crate::sea::codec::file::{SEAC_MAGIC, SeaFile, SeaFileHeader};
use crate::sea::codec::quantization::SeaResidualSize;
use crate::sea::encoder::EncoderSettings;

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

fn mean_abs_error(a: &[i16], b: &[i16]) -> u64 {
    a.iter()
        .zip(b.iter())
        .map(|(x, y)| (*x as i32 - *y as i32).unsigned_abs() as u64)
        .sum::<u64>()
        / a.len() as u64
}

#[test]
fn decode_cbr_round_trip_is_within_error_bounds() {
    let input = synthetic_frame();
    let mut file = SeaFile::new(header(), &EncoderSettings::default()).unwrap();
    let mut encoded = Vec::new();
    file.make_chunk(&input, &mut encoded).unwrap();
    let (chunk_info, mut lms, scale_factors, residuals, _) =
        parse_chunk(&encoded, &file.header).unwrap();

    let mut decoder = Decoder::init(1, chunk_info.scale_factor_bits as usize);
    let mut decoded = [0i16; 480];
    decoder
        .decode_cbr_into(
            &chunk_info,
            &mut lms,
            &scale_factors,
            &residuals,
            &mut decoded,
        )
        .unwrap();
    assert!(mean_abs_error(&input, &decoded) <= 2500);
}

#[test]
fn decode_vbr_round_trip_is_within_error_bounds() {
    let input = synthetic_frame();
    let settings = EncoderSettings {
        vbr: true,
        ..EncoderSettings::default()
    };
    let mut file = SeaFile::new(header(), &settings).unwrap();
    let mut encoded = Vec::new();
    file.make_chunk(&input, &mut encoded).unwrap();
    let (chunk_info, mut lms, scale_factors, residuals, vbr_residual_sizes) =
        parse_chunk(&encoded, &file.header).unwrap();

    let mut decoder = Decoder::init(1, chunk_info.scale_factor_bits as usize);
    let mut decoded = [0i16; 480];
    decoder
        .decode_vbr_into(
            &chunk_info,
            &mut lms,
            &scale_factors,
            &vbr_residual_sizes,
            &residuals,
            &mut decoded,
        )
        .unwrap();
    assert!(mean_abs_error(&input, &decoded) <= 2500);
}

#[test]
fn sea_error_variants_and_residual_size_boundaries() {
    assert!(matches!(
        parse_chunk(&[1, 0, 0], &header()),
        Err(SeaError::InvalidFrame)
    ));

    assert!(matches!(
        SeaFileHeader::from_frame(&[]),
        Err(SeaError::InvalidFile)
    ));

    let mut unsupported = Vec::new();
    unsupported.extend_from_slice(&SEAC_MAGIC.to_be_bytes());
    unsupported.push(2); // unsupported version
    unsupported.push(1); // channels
    unsupported.extend_from_slice(&64u16.to_le_bytes());
    unsupported.extend_from_slice(&480u16.to_le_bytes());
    unsupported.extend_from_slice(&16_000u32.to_le_bytes());
    assert!(matches!(
        SeaFileHeader::from_frame(&unsupported),
        Err(SeaError::UnsupportedVersion)
    ));

    assert_eq!(SeaResidualSize::try_from_u8(0), None);
    assert_eq!(SeaResidualSize::try_from_u8(1), Some(SeaResidualSize::One));
    assert_eq!(
        SeaResidualSize::try_from_u8(8),
        Some(SeaResidualSize::Eight)
    );
    assert_eq!(SeaResidualSize::try_from_u8(9), None);
}
