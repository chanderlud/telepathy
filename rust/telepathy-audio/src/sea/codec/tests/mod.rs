mod chunk;
mod decoder;

use super::bits::BitUnpacker;
use super::chunk::{ChunkInfo, SeaChunk};
use super::error::SeaError;
use super::file::SeaFileHeader;
use super::lms::SeaLMS;

type ParsedChunk = (ChunkInfo, Vec<SeaLMS>, Vec<u8>, Vec<u8>, Vec<u8>);

fn parse_chunk(encoded: &[u8], header: &SeaFileHeader) -> Result<ParsedChunk, SeaError> {
    let mut lms = Vec::<SeaLMS>::new();
    let mut scale_factors = Vec::new();
    let mut vbr_residual_sizes = Vec::new();
    let mut residuals = Vec::new();
    let mut vbr_bitlengths = Vec::new();
    let mut unpacker = BitUnpacker::new_const_bits(1);

    let chunk_info = SeaChunk::parse_into(
        encoded,
        header,
        false,
        &mut lms,
        &mut scale_factors,
        &mut vbr_residual_sizes,
        &mut residuals,
        &mut vbr_bitlengths,
        &mut unpacker,
    )?;

    Ok((
        chunk_info,
        lms,
        scale_factors,
        residuals,
        vbr_residual_sizes,
    ))
}
