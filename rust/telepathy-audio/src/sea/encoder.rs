use crate::sea::codec::file::is_valid_geometry;
use crate::sea::codec::{
    common::SeaError,
    file::{SeaFile, SeaFileHeader},
};
use bytes::BytesMut;
use nnnoiseless::FRAME_SIZE;

/// Highest VBR encoder effort; larger requests are clamped to this value.
pub const MAX_VBR_EFFORT: u8 = 6;

/// VBR encoder effort suggested for real-time calls. Measured on Linux
/// x86_64 it adds roughly 110 µs per 10 ms frame and about 1 dB of SNR over
/// the fast encoder; effort 6 costs about twice as much again for a further
/// ~0.3 dB.
pub const RECOMMENDED_VBR_EFFORT: u8 = 2;

#[derive(Debug, Clone, PartialEq)]
pub struct EncoderSettings {
    pub scale_factor_bits: u8,
    pub scale_factor_frames: u8,
    pub residual_bits: f32, // 2-8
    pub frames_per_chunk: u16,
    pub vbr: bool,
    /// VBR encoder effort, 0..=6. Zero keeps the fast two-candidate analysis
    /// and the scalar encode pass (output identical to earlier releases). One
    /// through six enable the residual-path beam search from upstream
    /// sea-codec v0.8.0, trading encode time for quality; larger values are
    /// clamped to [`MAX_VBR_EFFORT`]. Periods longer than 20 frames use the
    /// scalar pass. Ignored in CBR mode.
    pub vbr_residual_beam_width: u8,
}

impl Default for EncoderSettings {
    fn default() -> Self {
        Self {
            frames_per_chunk: 480,
            scale_factor_bits: 4,
            scale_factor_frames: 20,
            residual_bits: 3.0,
            vbr: false,
            vbr_residual_beam_width: 0,
        }
    }
}

impl EncoderSettings {
    pub(crate) fn validate(&self) -> Result<(), SeaError> {
        if !(1..=8).contains(&self.scale_factor_bits) {
            return Err(SeaError::InvalidParameters);
        }

        if self.scale_factor_frames == 0 {
            return Err(SeaError::InvalidParameters);
        }

        if !self.residual_bits.is_finite() {
            return Err(SeaError::InvalidParameters);
        }

        let residual_size = libm::floorf(self.residual_bits);
        if !(1.0..=8.0).contains(&residual_size) {
            return Err(SeaError::InvalidParameters);
        }

        if !self
            .frames_per_chunk
            .is_multiple_of(self.scale_factor_frames as u16)
        {
            return Err(SeaError::InvalidParameters);
        }

        Ok(())
    }
}

pub struct SeaEncoder {
    file: SeaFile,
    written_frames: u32,
    chunk_data: Vec<u8>,
}

impl SeaEncoder {
    fn validate_parameters(
        channels: u8,
        sample_rate: u32,
        settings: &EncoderSettings,
    ) -> Result<(), SeaError> {
        if sample_rate == 0 || !is_valid_geometry(channels, settings.frames_per_chunk) {
            return Err(SeaError::InvalidParameters);
        }

        Ok(())
    }

    pub fn new(
        channels: u8,
        sample_rate: u32,
        settings: EncoderSettings,
    ) -> Result<Self, SeaError> {
        Self::validate_parameters(channels, sample_rate, &settings)?;

        let header = SeaFileHeader {
            version: 1,
            channels,
            chunk_size: 0, // will be set later by the first chunk
            frames_per_chunk: settings.frames_per_chunk,
            sample_rate,
        };

        Ok(SeaEncoder {
            file: SeaFile::new(header, &settings)?,
            written_frames: 0,
            chunk_data: Vec::new(),
        })
    }

    pub fn encode_frame(
        &mut self,
        frame: [i16; FRAME_SIZE],
        buffer: &mut BytesMut,
    ) -> Result<(), SeaError> {
        let frames = self.file.header.frames_per_chunk as usize;

        // Reuse scratch buffer to avoid per-frame allocation
        self.chunk_data.clear();
        self.file.make_chunk(&frame, &mut self.chunk_data)?;
        assert_eq!(self.chunk_data.len(), self.file.header.chunk_size as usize);

        // encoded chunk is smaller than the original buffer, truncate it
        buffer.resize(self.chunk_data.len(), 0);
        // copy encoded data into truncated buffer
        buffer.copy_from_slice(&self.chunk_data);
        self.written_frames += frames as u32;

        Ok(())
    }

    pub fn chunk_size(&self) -> u16 {
        self.file.header.chunk_size
    }
}

#[cfg(test)]
mod tests {
    use super::{EncoderSettings, SeaEncoder};
    use crate::sea::codec::common::SeaError;

    #[test]
    fn new_rejects_zero_channels() {
        let result = SeaEncoder::new(0, 48_000, EncoderSettings::default());
        assert!(matches!(result, Err(SeaError::InvalidParameters)));
    }

    #[test]
    fn new_rejects_zero_sample_rate() {
        let result = SeaEncoder::new(1, 0, EncoderSettings::default());
        assert!(matches!(result, Err(SeaError::InvalidParameters)));
    }
}
