use crate::processor::NETWORK_FRAME;
use crate::sea::codec::SeaError;
use crate::sea::codec::file::{SeaFile, SeaFileHeader};
use nnnoiseless::FRAME_SIZE;

/// Decodes the frames of a [`SeaEncoder`](crate::sea::SeaEncoder). A frame does not
/// depend on the ones before it, so a lost frame does not damage the next.
pub struct SeaDecoder {
    file: SeaFile,
}

impl SeaDecoder {
    /// Returns an error if the header describes frames that this crate cannot decode.
    pub fn new(header: SeaFileHeader) -> Result<Self, SeaError> {
        Ok(Self {
            file: SeaFile::new_for_decoding(header)?,
        })
    }

    pub(crate) fn new_tagged(sample_rate: u32) -> Result<Self, SeaError> {
        let header = SeaFileHeader {
            version: 1,
            channels: 1,
            chunk_size: NETWORK_FRAME as u16,
            frames_per_chunk: FRAME_SIZE as u16,
            sample_rate,
        };
        Ok(Self {
            file: SeaFile::new_for_tagged_decoding(header)?,
        })
    }

    /// Writes the interleaved samples of one encoded frame to `output`.
    pub fn decode_frame(
        &mut self,
        frame: &[u8],
        output: &mut [i16; FRAME_SIZE],
    ) -> Result<(), SeaError> {
        self.file.samples_from_frame(frame, output)
    }

    /// Returns the header that the decoder was built with.
    pub fn get_header(&self) -> SeaFileHeader {
        self.file.header.clone()
    }
}
