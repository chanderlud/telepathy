use super::{
    bits::{BitPacker, BitUnpacker},
    chunk::{SeaChunk, SeaChunkType},
    common::{SEAC_MAGIC, SeaEncoderTrait, SeaError},
    decoder::Decoder,
    encoder_cbr::CbrEncoder,
    encoder_vbr::VbrEncoder,
    lms::SeaLMS,
};
use crate::format::AudioFormat;
use crate::sea::encoder::EncoderSettings;
use nnnoiseless::FRAME_SIZE;

#[derive(Debug, Clone)]
pub struct SeaFileHeader {
    pub version: u8,
    pub channels: u8,
    pub chunk_size: u16,
    pub frames_per_chunk: u16,
    pub sample_rate: u32,
}

impl SeaFileHeader {
    fn validate(&self) -> Result<(), SeaError> {
        if self.version != 1 {
            return Err(SeaError::UnsupportedVersion);
        }
        if self.channels == 0
            || self.chunk_size < 16
            || self.frames_per_chunk == 0
            || self.sample_rate == 0
        {
            return Err(SeaError::InvalidFile);
        }
        if !is_valid_geometry(self.channels, self.frames_per_chunk) {
            return Err(SeaError::InvalidFile);
        }
        Ok(())
    }

    pub fn from_frame(frame: &[u8]) -> Result<Self, SeaError> {
        if frame.len() < 14 {
            return Err(SeaError::InvalidFile);
        }

        let magic = u32::from_be_bytes([frame[0], frame[1], frame[2], frame[3]]);
        if magic != SEAC_MAGIC {
            return Err(SeaError::InvalidFile);
        }
        let version = frame[4];
        let channels = frame[5];
        let chunk_size = u16::from_le_bytes([frame[6], frame[7]]);
        let frames_per_chunk = u16::from_le_bytes([frame[8], frame[9]]);
        let sample_rate = u32::from_le_bytes([frame[10], frame[11], frame[12], frame[13]]);

        let res = Self {
            version,
            channels,
            chunk_size,
            frames_per_chunk,
            sample_rate,
        };

        res.validate()?;
        // The range applies to parsed files only. A live stream builds its
        // decoder from a device rate, which can be higher.
        res.audio_format()?;
        Ok(res)
    }

    pub(crate) fn audio_format(&self) -> Result<AudioFormat, SeaError> {
        AudioFormat::new(self.channels.into(), self.sample_rate).map_err(|_| SeaError::InvalidFile)
    }

    pub fn serialize(&self) -> [u8; 14] {
        let mut output = [0u8; 14];
        output[0..4].copy_from_slice(&SEAC_MAGIC.to_be_bytes());
        output[4] = self.version;
        output[5] = self.channels;
        output[6..8].copy_from_slice(&self.chunk_size.to_le_bytes());
        output[8..10].copy_from_slice(&self.frames_per_chunk.to_le_bytes());
        output[10..14].copy_from_slice(&self.sample_rate.to_le_bytes());
        output
    }
}

#[expect(
    clippy::large_enum_variant,
    reason = "keeping encoders inline avoids heap allocation and per-chunk pointer indirection"
)]
pub(crate) enum ActiveEncoder {
    Cbr(CbrEncoder),
    Vbr(VbrEncoder),
}

pub(crate) struct ChunkSerializer {
    pub(crate) packer: BitPacker,
    pub(crate) unpacker: BitUnpacker,
}

impl ChunkSerializer {
    fn new() -> Self {
        Self {
            packer: BitPacker::default(),
            unpacker: BitUnpacker::new_const_bits(1),
        }
    }
}

const DEFAULT_SCALE_FACTOR_FRAMES: usize = 20;

pub(crate) fn is_valid_geometry(channels: u8, frames_per_chunk: u16) -> bool {
    (channels as usize).checked_mul(frames_per_chunk as usize) == Some(FRAME_SIZE)
}

fn scratch_capacities(
    frames_per_chunk: usize,
    channels: usize,
    scale_factor_frames: usize,
) -> (usize, usize, usize, usize) {
    let safe_scale_factor_frames = scale_factor_frames.max(1);
    let scale_factor_items = frames_per_chunk.div_ceil(safe_scale_factor_frames) * channels;
    let residual_items = frames_per_chunk * channels;
    (
        scale_factor_items,
        scale_factor_items,
        residual_items,
        residual_items,
    )
}

pub struct SeaFile {
    pub header: SeaFileHeader,

    pub(crate) decoder: Option<Decoder>,

    pub(crate) encoder: Option<ActiveEncoder>,
    pub(crate) encoder_settings: Option<EncoderSettings>,

    // Scratch buffers for chunk serialization/deserialization
    chunk_serializer: ChunkSerializer,
    scratch_lms: Vec<SeaLMS>,
    scratch_scale_factors: Vec<u8>,
    scratch_vbr_residual_sizes: Vec<u8>,
    scratch_residuals: Vec<u8>,
    scratch_vbr_bitlengths: Vec<u8>,
    lms_snapshot: Vec<SeaLMS>,
}

impl SeaFile {
    pub fn new(
        header: SeaFileHeader,
        encoder_settings: &EncoderSettings,
    ) -> Result<Self, SeaError> {
        if !is_valid_geometry(header.channels, header.frames_per_chunk) {
            return Err(SeaError::InvalidParameters);
        }
        encoder_settings.validate()?;

        let encoder = if encoder_settings.vbr {
            let vbr_encoder = VbrEncoder::new(&header, &encoder_settings.clone());
            Some(ActiveEncoder::Vbr(vbr_encoder))
        } else {
            let cbr_encoder = CbrEncoder::new(&header, &encoder_settings.clone());
            Some(ActiveEncoder::Cbr(cbr_encoder))
        };

        let channels = header.channels as usize;
        let frames_per_chunk = header.frames_per_chunk as usize;
        let (scale_factor_items, vbr_residual_sizes_items, residual_items, vbr_bitlength_items) =
            scratch_capacities(
                frames_per_chunk,
                channels,
                encoder_settings.scale_factor_frames as usize,
            );

        Ok(SeaFile {
            header,
            decoder: None,
            encoder,
            encoder_settings: Some(encoder_settings.clone()),
            chunk_serializer: ChunkSerializer::new(),
            scratch_lms: Vec::with_capacity(channels),
            scratch_scale_factors: Vec::with_capacity(scale_factor_items),
            scratch_vbr_residual_sizes: Vec::with_capacity(vbr_residual_sizes_items),
            scratch_residuals: Vec::with_capacity(residual_items),
            scratch_vbr_bitlengths: Vec::with_capacity(vbr_bitlength_items),
            lms_snapshot: Vec::with_capacity(channels),
        })
    }

    pub fn new_for_decoding(header: SeaFileHeader) -> Result<Self, SeaError> {
        header.validate()?;
        let channels = header.channels as usize;
        let frames_per_chunk = header.frames_per_chunk as usize;
        let (scale_factor_items, vbr_residual_sizes_items, residual_items, vbr_bitlength_items) =
            scratch_capacities(frames_per_chunk, channels, DEFAULT_SCALE_FACTOR_FRAMES);

        Ok(SeaFile {
            header,
            decoder: None,
            encoder: None,
            encoder_settings: None,
            chunk_serializer: ChunkSerializer::new(),
            scratch_lms: Vec::with_capacity(channels),
            scratch_scale_factors: Vec::with_capacity(scale_factor_items),
            scratch_vbr_residual_sizes: Vec::with_capacity(vbr_residual_sizes_items),
            scratch_residuals: Vec::with_capacity(residual_items),
            scratch_vbr_bitlengths: Vec::with_capacity(vbr_bitlength_items),
            lms_snapshot: Vec::with_capacity(channels),
        })
    }

    pub fn make_chunk(&mut self, samples: &[i16], output: &mut Vec<u8>) -> Result<(), SeaError> {
        let encoder_settings = self.encoder_settings.as_ref().unwrap();
        let encoder = self.encoder.as_mut().unwrap();

        // Snapshot LMS using clone_from to reuse allocation
        match encoder {
            ActiveEncoder::Cbr(encoder) => {
                self.lms_snapshot.clone_from(encoder.get_lms());
            }
            ActiveEncoder::Vbr(encoder) => {
                self.lms_snapshot.clone_from(encoder.get_lms());
            }
        }

        // Encode into scratch buffers
        // For CBR, residual_bits will remain empty; for VBR it will be populated
        match encoder {
            ActiveEncoder::Cbr(encoder) => {
                self.scratch_vbr_residual_sizes.clear();
                encoder.encode_into(
                    samples,
                    &mut self.scratch_scale_factors,
                    &mut self.scratch_residuals,
                    &mut self.scratch_vbr_residual_sizes,
                );
            }
            ActiveEncoder::Vbr(encoder) => encoder.encode_into(
                samples,
                &mut self.scratch_scale_factors,
                &mut self.scratch_residuals,
                &mut self.scratch_vbr_residual_sizes,
            ),
        }

        // Serialize chunk directly into caller-provided output buffer
        SeaChunk::serialize_into(
            &self.header,
            &self.lms_snapshot,
            encoder_settings,
            &self.scratch_scale_factors,
            &self.scratch_vbr_residual_sizes,
            &self.scratch_residuals,
            output,
            &mut self.chunk_serializer.packer,
        )?;

        if self.header.chunk_size == 0 {
            self.header.chunk_size = output.len() as u16;
        }

        let full_samples_len =
            self.header.frames_per_chunk as usize * self.header.channels as usize;

        if samples.len() == full_samples_len {
            assert_eq!(self.header.chunk_size, output.len() as u16);
        }

        Ok(())
    }

    pub fn samples_from_frame(
        &mut self,
        frame: &[u8],
        output: &mut [i16; 480],
    ) -> Result<(), SeaError> {
        // Parse chunk into scratch buffers
        let chunk_info = SeaChunk::parse_into(
            frame,
            &self.header,
            &mut self.scratch_lms,
            &mut self.scratch_scale_factors,
            &mut self.scratch_vbr_residual_sizes,
            &mut self.scratch_residuals,
            &mut self.scratch_vbr_bitlengths,
            &mut self.chunk_serializer.unpacker,
        )?;

        if self.decoder.is_none() {
            self.decoder = Some(Decoder::init(
                self.header.channels as usize,
                chunk_info.scale_factor_bits as usize,
            ));
        }
        let decoder = self.decoder.as_mut().unwrap();

        let expected_len = self.header.frames_per_chunk as usize * self.header.channels as usize;
        if output.len() != expected_len {
            return Err(SeaError::InvalidFrame);
        }

        match chunk_info.chunk_type {
            SeaChunkType::Cbr => decoder.decode_cbr_into(
                &chunk_info,
                &mut self.scratch_lms,
                &self.scratch_scale_factors,
                &self.scratch_residuals,
                &mut output[..expected_len],
            )?,
            SeaChunkType::Vbr => decoder.decode_vbr_into(
                &chunk_info,
                &mut self.scratch_lms,
                &self.scratch_scale_factors,
                &self.scratch_vbr_residual_sizes,
                &self.scratch_residuals,
                &mut output[..expected_len],
            )?,
        }

        Ok(())
    }
}
