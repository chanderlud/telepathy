mod beam_refinement;
mod beam_search;
mod bit_allocation;

use super::SeaEncoderTrait;
use super::scale_factor_search::EncoderBase;
use crate::sea::codec::file::SeaFileHeader;
use crate::sea::codec::lms::SeaLMS;
use crate::sea::codec::quantization::SeaResidualSize;
use crate::sea::encoder::EncoderSettings;
use beam_search::{MAX_PERIOD_FRAMES, ResidualBeamSearch};

// Share of periods per width, as [unused, target-1, target, target+1, target+2,
// unused]. The fast path keeps the v0.7.0 shares so that its output is unchanged.
const FAST_RESIDUAL_DISTRIBUTION: [f32; 6] = [0.00, 0.00, 0.95, 0.05, 0.00, 0.00];
const STANDARD_RESIDUAL_DISTRIBUTION: [f32; 6] = [0.00, 0.00, 0.90, 0.10, 0.00, 0.00];
const HIGH_RATE_RESIDUAL_DISTRIBUTION: [f32; 6] = [0.00, 0.00, 0.85, 0.15, 0.00, 0.00];
const STANDARD_DISTRIBUTION_RATE_CORRECTION: f32 = 0.0016;
const HIGH_RATE_DISTRIBUTION_RATE_CORRECTION: f32 = 0.0008;

pub struct VbrEncoder {
    channels: usize,
    scale_factor_frames: u8,
    vbr_target_bitrate: f32,
    residual_distribution: [f32; 6],
    /// Two-candidate analysis and scalar encode (`vbr_residual_beam_width == 0`).
    fast_mode: bool,
    beam: Option<ResidualBeamSearch>,
    base_encoder: EncoderBase,

    // Shared encode scratch
    scratch_ranks: Vec<u64>,
    scratch_residual_sizes: Vec<SeaResidualSize>,

    // Analysis pass scratch
    scratch_errors: Vec<u64>,
    scratch_indices: Vec<u16>,
    scratch_lms_backup: Vec<SeaLMS>,
    scratch_analyze_scale_factors: Vec<u8>,
    scratch_analyze_residuals: Vec<u8>,

    // Beam encode pass scratch
    beam_scratch: BeamScratch,
}

impl VbrEncoder {
    pub fn new(file_header: &SeaFileHeader, encoder_settings: &EncoderSettings) -> Self {
        let channels = file_header.channels as usize;
        let frames_per_chunk = file_header.frames_per_chunk as usize;
        let scale_factor_frames = encoder_settings.scale_factor_frames as usize;
        let scale_factor_items = (frames_per_chunk / scale_factor_frames) * channels;
        let period_samples = scale_factor_frames * channels;
        let beam_width = encoder_settings.vbr_residual_beam_width as usize;

        let fast_mode = beam_width == 0;
        let high_rate_distribution = (7.0..8.0).contains(&encoder_settings.residual_bits);
        let (residual_distribution, rate_correction) = if fast_mode {
            (FAST_RESIDUAL_DISTRIBUTION, 0.0)
        } else if high_rate_distribution {
            (
                HIGH_RATE_RESIDUAL_DISTRIBUTION,
                HIGH_RATE_DISTRIBUTION_RATE_CORRECTION,
            )
        } else {
            (
                STANDARD_RESIDUAL_DISTRIBUTION,
                STANDARD_DISTRIBUTION_RATE_CORRECTION,
            )
        };

        // The beam traces at most MAX_PERIOD_FRAMES frames per period; other
        // geometries keep the scalar encode pass.
        let beam = (!fast_mode
            && encoder_settings.residual_bits >= 1.0
            && scale_factor_frames <= MAX_PERIOD_FRAMES)
            .then(|| {
                ResidualBeamSearch::new(
                    channels,
                    encoder_settings.scale_factor_bits as usize,
                    beam_width,
                )
            });

        VbrEncoder {
            channels,
            scale_factor_frames: encoder_settings.scale_factor_frames,
            vbr_target_bitrate: Self::get_normalized_vbr_bitrate(
                encoder_settings,
                residual_distribution,
                rate_correction,
            ),
            residual_distribution,
            fast_mode,
            beam,
            base_encoder: EncoderBase::new(channels, encoder_settings.scale_factor_bits as usize),
            scratch_ranks: Vec::with_capacity(channels),
            scratch_residual_sizes: Vec::with_capacity(channels),
            scratch_errors: Vec::with_capacity(scale_factor_items),
            scratch_indices: Vec::with_capacity(scale_factor_items),
            scratch_lms_backup: Vec::with_capacity(channels),
            scratch_analyze_scale_factors: Vec::with_capacity(period_samples),
            scratch_analyze_residuals: Vec::with_capacity(period_samples),
            beam_scratch: BeamScratch {
                period_lms: Vec::with_capacity(channels),
                greedy_lms: Vec::with_capacity(channels),
                greedy_factors: Vec::with_capacity(channels),
                greedy_residuals: Vec::with_capacity(period_samples),
            },
        }
    }

    /// Must run before every `encode_into`. Returns the state the chunk header
    /// carries.
    pub fn begin_chunk(&mut self) -> &Vec<SeaLMS> {
        self.base_encoder.begin_chunk()
    }

    fn analyze(&mut self, input_slice: &[i16], residual_bits: &mut Vec<u8>) {
        // Upstream analyses at base + 1, which measured worse here and would
        // panic in `SeaResidualSize::from` once the target reaches 8.
        let analyze_residual_size =
            SeaResidualSize::from(Self::base_residual_bits(self.vbr_target_bitrate));

        let slice_size = self.scale_factor_frames as usize * self.channels;

        self.scratch_lms_backup.clone_from(&self.base_encoder.lms);

        self.scratch_residual_sizes
            .resize(self.channels, analyze_residual_size);
        self.scratch_residual_sizes.fill(analyze_residual_size);

        self.scratch_analyze_scale_factors.resize(slice_size, 0);
        self.scratch_analyze_residuals.resize(slice_size, 0);

        let errors_len = (input_slice.len() / self.channels)
            .div_ceil(self.scale_factor_frames as usize)
            * self.channels;
        self.scratch_errors.resize(errors_len, 0);

        for (slice_index, input_slice_chunk) in input_slice.chunks(slice_size).enumerate() {
            if self.fast_mode {
                self.base_encoder.get_residuals_for_chunk_fast(
                    input_slice_chunk,
                    &self.scratch_residual_sizes,
                    &mut self.scratch_analyze_scale_factors,
                    &mut self.scratch_analyze_residuals,
                    &mut self.scratch_errors[slice_index * self.channels..],
                );
            } else {
                // Rate-distortion analysis must rank periods by decoded error
                // alone; the LMS-stability penalty would bias that ranking.
                self.base_encoder.get_residuals_for_chunk_exact_sse(
                    input_slice_chunk,
                    &self.scratch_residual_sizes,
                    &mut self.scratch_analyze_scale_factors,
                    &mut self.scratch_analyze_residuals,
                    &mut self.scratch_errors[slice_index * self.channels..],
                );
            }
        }

        self.base_encoder.lms.clone_from(&self.scratch_lms_backup);

        Self::choose_residual_len_from_errors(
            self.vbr_target_bitrate,
            self.residual_distribution,
            self.scale_factor_frames,
            !self.fast_mode,
            input_slice.len(),
            &self.scratch_errors,
            &mut self.scratch_indices,
            residual_bits,
        );
    }
}

impl SeaEncoderTrait for VbrEncoder {
    fn encode_into(
        &mut self,
        samples: &[i16],
        scale_factors: &mut Vec<u8>,
        residuals: &mut Vec<u8>,
        residual_bits: &mut Vec<u8>,
    ) {
        let scale_factors_len = (samples.len() / self.channels)
            .div_ceil(self.scale_factor_frames as usize)
            * self.channels;
        scale_factors.resize(scale_factors_len, 0);
        residuals.resize(samples.len(), 0);

        self.analyze(samples, residual_bits);
        self.beam_scratch
            .period_lms
            .clone_from(&self.base_encoder.lms);

        let slice_size = self.scale_factor_frames as usize * self.channels;

        self.scratch_residual_sizes
            .resize(self.channels, SeaResidualSize::from(2));
        self.scratch_ranks.resize(self.channels, 0);

        for (slice_index, input_slice) in samples.chunks(slice_size).enumerate() {
            for channel_offset in 0..self.channels {
                self.scratch_residual_sizes[channel_offset] = SeaResidualSize::from(
                    residual_bits[slice_index * self.channels + channel_offset],
                );
            }

            let Some(beam) = self.beam.as_ref() else {
                let residual_sizes = std::mem::take(&mut self.scratch_residual_sizes);
                if self.fast_mode {
                    self.base_encoder.get_residuals_for_chunk(
                        input_slice,
                        &residual_sizes,
                        &mut scale_factors[slice_index * self.channels..],
                        &mut residuals[slice_index * slice_size..],
                        &mut self.scratch_ranks,
                    );
                } else {
                    // Periods too long for the beam keep the non-fast scoring.
                    self.base_encoder.get_residuals_for_chunk_exact_sse(
                        input_slice,
                        &residual_sizes,
                        &mut scale_factors[slice_index * self.channels..],
                        &mut residuals[slice_index * slice_size..],
                        &mut self.scratch_ranks,
                    );
                }
                self.scratch_residual_sizes = residual_sizes;
                continue;
            };

            Self::refine_period_with_beam(
                beam,
                self.channels,
                self.scale_factor_frames,
                &mut self.base_encoder,
                &mut self.beam_scratch,
                &self.scratch_residual_sizes,
                &mut self.scratch_ranks,
                slice_index,
                input_slice,
                scale_factors,
                residuals,
            );
        }

        if self.beam.is_some() {
            self.base_encoder
                .lms
                .clone_from(&self.beam_scratch.period_lms);
        }
    }
}

/// Reusable buffers for the beam encode pass. Kept separate from the other
/// scratch so the pass can borrow it while `beam` is borrowed as well.
#[derive(Default)]
struct BeamScratch {
    /// Running LMS state across the periods of a chunk; refined paths replace greedy
    /// ones here.
    period_lms: Vec<SeaLMS>,
    greedy_lms: Vec<SeaLMS>,
    greedy_factors: Vec<u8>,
    greedy_residuals: Vec<u8>,
}

#[cfg(test)]
mod tests;
