use super::beam_search::{BeamPeriod, MAX_PERIOD_FRAMES, ResidualBeamSearch};
use super::{BeamScratch, VbrEncoder};
use crate::sea::codec::encoder::scale_factor_search::EncoderBase;
use crate::sea::codec::lms::SeaLMS;
use crate::sea::codec::quantization::SeaResidualSize;

impl VbrEncoder {
    /// Encodes one period greedily, then takes the beam's path where it is
    /// better. The running LMS state is in `scratch.period_lms`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn refine_period_with_beam(
        beam: &ResidualBeamSearch,
        channels: usize,
        scale_factor_frames: u8,
        base_encoder: &mut EncoderBase,
        scratch: &mut BeamScratch,
        residual_sizes: &[SeaResidualSize],
        ranks: &mut [u64],
        period_index: usize,
        input: &[i16],
        scale_factors: &mut [u8],
        residuals: &mut [u8],
    ) {
        let slice_size = scale_factor_frames as usize * channels;
        let frames = input.len() / channels;

        scratch.greedy_lms.resize(channels, SeaLMS::new());
        scratch.greedy_factors.resize(channels, 0);
        scratch.greedy_residuals.resize(slice_size, 0);

        base_encoder.lms.clone_from(&scratch.period_lms);
        base_encoder.get_residuals_for_chunk_exact_sse(
            input,
            residual_sizes,
            &mut scratch.greedy_factors,
            &mut scratch.greedy_residuals,
            ranks,
        );
        scratch.greedy_lms.clone_from(&base_encoder.lms);

        for channel in 0..channels {
            let width = residual_sizes[channel] as usize;
            let factor = scratch.greedy_factors[channel] as usize;

            let search_period = BeamPeriod {
                input,
                frames,
                channel,
                initial_lms: &scratch.period_lms[channel],
                fallback_lms: &scratch.greedy_lms[channel],
                fallback_residuals: &scratch.greedy_residuals,
            };

            let (error, mut next_lms, mut symbols) =
                beam.refine_period(&search_period, factor, width);
            let mut chosen_factor = factor;
            let mut chosen_error = error;

            if let Some(second_factor) =
                beam.ambiguous_neighbor_factor(&search_period, factor, width)
            {
                let (second_error, second_lms, second_symbols) =
                    beam.refine_period(&search_period, second_factor, width);
                if second_error < error {
                    next_lms = second_lms;
                    symbols = second_symbols;
                    chosen_factor = second_factor;
                    chosen_error = second_error;
                }
            }

            // The beam only replaces the greedy path when it beats it outright.
            if chosen_error >= ranks[channel] {
                next_lms = scratch.greedy_lms[channel].clone();
                // Only `frames` entries exist; the rest of the fixed-size
                // array stays zero for periods shorter than MAX_PERIOD_FRAMES.
                symbols = [0u8; MAX_PERIOD_FRAMES];
                for (frame, symbol) in symbols.iter_mut().take(frames).enumerate() {
                    *symbol = scratch.greedy_residuals[frame * channels + channel];
                }
                chosen_factor = factor;
            }

            scale_factors[period_index * channels + channel] = chosen_factor as u8;
            scratch.period_lms[channel] = next_lms;
            for frame in 0..frames {
                residuals[period_index * slice_size + frame * channels + channel] = symbols[frame];
            }
        }
    }
}
