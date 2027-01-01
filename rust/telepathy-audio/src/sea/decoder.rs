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

    pub(crate) fn new_tagged(header: SeaFileHeader) -> Result<Self, SeaError> {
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
