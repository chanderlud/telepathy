use crate::sea::codec::SeaError;
use crate::sea::codec::file::{SeaFile, SeaFileHeader, is_valid_geometry};
use bytes::BytesMut;
use nnnoiseless::FRAME_SIZE;

/// Highest VBR encoder effort; larger requests are clamped to this value.
pub const MAX_VBR_EFFORT: u8 = 6;

/// VBR encoder effort suggested for real-time calls. It gains about 1 dB of SNR
/// over the fast encoder, and higher efforts cost far more encode time for little
/// more.
pub const RECOMMENDED_VBR_EFFORT: u8 = 2;

pub(super) const DEFAULT_SCALE_FACTOR_BITS: u8 = 4;
pub(super) const DEFAULT_SCALE_FACTOR_FRAMES: u8 = 20;

/// Quality and layout of the encoded frames. The defaults are for mono.
#[derive(Debug, Clone, PartialEq)]
pub struct EncoderSettings {
    /// Bits per scale factor, from 1 to 8.
    pub scale_factor_bits: u8,
    /// Samples per channel that share a scale factor. It must divide
    /// `frames_per_chunk`.
    pub scale_factor_frames: u8,
    /// Bits per sample, from 1.0 to 8.0. CBR ignores the fraction.
    pub residual_bits: f32,
    /// Samples per channel in a frame. Times the channel count, this must be
    /// [`FRAME_SIZE`](crate::FRAME_SIZE).
    pub frames_per_chunk: u16,
    /// Spends more bits on the parts of a frame that need them. All frames keep one size.
    pub vbr: bool,
    /// VBR encoder effort, from 0 to [`MAX_VBR_EFFORT`]. Zero keeps the fast
    /// encoder, and higher values add a beam search for periods of up to 20
    /// frames. Ignored in CBR mode.
    pub vbr_residual_beam_width: u8,
}

impl Default for EncoderSettings {
    fn default() -> Self {
        Self {
            frames_per_chunk: 480,
            scale_factor_bits: DEFAULT_SCALE_FACTOR_BITS,
            scale_factor_frames: DEFAULT_SCALE_FACTOR_FRAMES,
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

/// Encodes frames of [`FRAME_SIZE`](crate::FRAME_SIZE) interleaved samples.
pub struct SeaEncoder {
    file: SeaFile,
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

    /// Returns [`SeaError::InvalidParameters`] if a setting is out of range.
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
            chunk_data: Vec::new(),
        })
    }

    /// Replaces the contents of `buffer` with the encoded frame.
    pub fn encode_frame(
        &mut self,
        frame: [i16; FRAME_SIZE],
        buffer: &mut BytesMut,
    ) -> Result<(), SeaError> {
        self.file.make_chunk(&frame, &mut self.chunk_data)?;
        buffer.clear();
        buffer.extend_from_slice(&self.chunk_data);
        Ok(())
    }

    pub(crate) fn encode_packet(
        &mut self,
        frame: &[i16; FRAME_SIZE],
        header_size: usize,
    ) -> Result<Vec<u8>, SeaError> {
        let mut packet = Vec::new();
        self.file
            .make_chunk_with_header(frame, header_size, &mut packet)?;
        Ok(packet)
    }

    /// The size of every encoded frame in bytes, or 0 before the first one.
    pub fn chunk_size(&self) -> u16 {
        self.file.header.chunk_size
    }
}
