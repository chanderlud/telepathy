use super::parse_chunk;
use crate::sea::codec::bits::BitUnpacker;
use crate::sea::codec::chunk::{SeaChunk, SeaChunkType};
use crate::sea::codec::error::SeaError;
use crate::sea::codec::file::SeaFileHeader;
use crate::sea::codec::lms::{LMS_LEN, SeaLMS};
use crate::sea::codec::quantization::SeaResidualSize;

#[test]
fn parse_rejects_out_of_range_vbr_residual_sizes() {
    let header = SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: 1024,
        frames_per_chunk: 480,
        sample_rate: 16_000,
    };

    let mut encoded = Vec::new();
    // The packed 2-bit sizes make relative + residual_size - 1 exceed 8.
    encoded.extend_from_slice(&[
        SeaChunkType::Vbr as u8,
        (4 << 4) | SeaResidualSize::Eight as u8,
        20,
        0x5A,
    ]);
    let lms_bytes = [0u8; LMS_LEN * 4];
    encoded.extend_from_slice(&lms_bytes);
    // One scale-factor item of 4 bits -> 1 byte.
    encoded.push(0b0000_0000);
    // One packed 2-bit relative value of 3 (derived 3 + 8 - 1 = 10,
    // out of range) plus padding.
    encoded.push(0b0000_0011);
    // Packed residuals for a full subchunk at the base residual size.
    encoded.extend_from_slice(&[0u8; 240]);

    let mut lms = Vec::<SeaLMS>::new();
    let mut scale_factors = Vec::new();
    let mut vbr_residual_sizes = Vec::new();
    let mut residuals = Vec::new();
    let mut vbr_bitlengths = Vec::new();
    let mut unpacker = BitUnpacker::new_const_bits(1);

    assert!(matches!(
        SeaChunk::parse_into(
            &encoded,
            &header,
            false,
            &mut lms,
            &mut scale_factors,
            &mut vbr_residual_sizes,
            &mut residuals,
            &mut vbr_bitlengths,
            &mut unpacker,
        ),
        Err(SeaError::InvalidFrame)
    ));
}

#[test]
fn from_slice_rejects_malformed_chunk_headers() {
    let header = SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: 128,
        frames_per_chunk: 480,
        sample_rate: 16_000,
    };

    let invalid_type = [0xFF, 0x31, 20, 0x5A];
    assert!(matches!(
        parse_chunk(&invalid_type, &header),
        Err(SeaError::InvalidFrame)
    ));

    let invalid_scalefactor_bits = [0x01, 0x01, 20, 0x5A];
    assert!(matches!(
        parse_chunk(&invalid_scalefactor_bits, &header),
        Err(SeaError::InvalidFrame)
    ));
}
