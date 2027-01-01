use crate::sea::codec::SeaError;
use crate::sea::codec::file::{SeaFile, SeaFileHeader};
use nnnoiseless::FRAME_SIZE;

pub struct SeaDecoder {
    file: SeaFile,
}

impl SeaDecoder {
    pub fn new(header: SeaFileHeader) -> Result<Self, SeaError> {
        Ok(Self {
            file: SeaFile::new_for_decoding(header)?,
        })
    }

    pub fn decode_frame(
        &mut self,
        frame: &[u8],
        output: &mut [i16; FRAME_SIZE],
    ) -> Result<(), SeaError> {
        self.file.samples_from_frame(frame, output)
    }

    pub fn get_header(&self) -> SeaFileHeader {
        self.file.header.clone()
    }
}
