use crate::sea::{
    codec::{
        common::SeaResidualSize,
        encoder_vbr_beam::{BeamPeriod, MAX_PERIOD_FRAMES, ResidualBeamSearch},
        lms::LMS_LEN,
    },
    encoder::EncoderSettings,
};

use super::{common::SeaEncoderTrait, encoder_base::EncoderBase, file::SeaFileHeader, lms::SeaLMS};

// Share of periods per residual width:
// ([unused, target-1, target, target+1, target+2, unused])
//
// Upstream sea-codec v0.8.0 pairs the wider distributions with the beam
// search; the fast path keeps the v0.7.0 distribution so its output is
// unchanged.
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

/// Reusable buffers for the beam encode pass. Kept separate from the other
/// scratch so the pass can borrow it while `beam` is borrowed as well.
#[derive(Default)]
struct BeamScratch {
    /// Running LMS state across periods; refined paths replace greedy ones here.
    period_lms: Vec<SeaLMS>,
    greedy_lms: Vec<SeaLMS>,
    greedy_factors: Vec<u8>,
    greedy_residuals: Vec<u8>,
}

impl VbrEncoder {
    fn clamp_residual_bits(bits: u8) -> u8 {
        bits.clamp(1, 8)
    }

    fn base_residual_bits(vbr_target_bitrate: f32) -> u8 {
        Self::clamp_residual_bits(vbr_target_bitrate as u8)
    }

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

    pub fn get_lms(&self) -> &Vec<SeaLMS> {
        &self.base_encoder.lms
    }

    fn get_normalized_vbr_bitrate(
        encoder_settings: &EncoderSettings,
        distribution: [f32; 6],
        correction: f32,
    ) -> f32 {
        let mut vbr_bitrate = encoder_settings.residual_bits - correction;

        // compensate lms
        vbr_bitrate -= (LMS_LEN as f32 * 16.0 * 2.0) / encoder_settings.frames_per_chunk as f32;

        // compensate scale factor data
        vbr_bitrate -=
            encoder_settings.scale_factor_bits as f32 / encoder_settings.scale_factor_frames as f32;

        // compensate vbr data
        vbr_bitrate -= 2.0 / encoder_settings.scale_factor_frames as f32;

        // compensate with target distribution
        let base_residuals = libm::floorf(encoder_settings.residual_bits);
        let new_bitrate = distribution[1] * (base_residuals - 1.0)
            + distribution[2] * base_residuals
            + distribution[3] * (base_residuals + 1.0)
            + distribution[4] * (base_residuals + 2.0);
        vbr_bitrate -= new_bitrate - base_residuals;

        vbr_bitrate
    }

    // Returns item counts for [target-1, target, target+1, target+2].
    fn distribution_percentages(distribution: [f32; 6], target_rate: f32) -> [f32; 4] {
        let (frac, _) = libm::modff(target_rate);

        let mut percentages = [0f32; 4];
        for (i, percentage) in percentages.iter_mut().enumerate() {
            *percentage = distribution[i] * frac + distribution[i + 1] * (1.0 - frac);
        }
        percentages
    }

    /// Fast-path split: floor every bucket and give the whole remainder to the
    /// base width. Kept as is so fast-mode output stays identical to master.
    fn interpolate_distribution_floored(
        distribution: [f32; 6],
        items: usize,
        target_rate: f32,
    ) -> [usize; 4] {
        let percentages = Self::distribution_percentages(distribution, target_rate);

        let mut res = [0usize; 4];
        let mut assigned = 0usize;
        for (i, percentage) in percentages.iter().enumerate() {
            res[i] = libm::floorf(items as f32 * percentage) as usize;
            assigned += res[i];
        }
        res[1] += items - assigned;

        res
    }

    /// Upstream v0.8.0 split: re-applies the proportions to whatever is left
    /// over, so a remainder of two or more can also land on target+1. The
    /// v0.8.0 rate corrections were tuned against this behaviour.
    fn interpolate_distribution_proportional(
        distribution: [f32; 6],
        items: usize,
        target_rate: f32,
    ) -> [usize; 4] {
        let percentages = Self::distribution_percentages(distribution, target_rate);

        let mut res = [0usize; 4];
        let mut assigned = 0usize;
        while assigned < items {
            let remaining = items - assigned;
            for (bucket, percentage) in percentages.iter().enumerate() {
                let count = libm::floorf(remaining as f32 * percentage) as usize;
                assigned += count;
                res[bucket] += count;
            }

            // Too little left to split by the proportions: it goes to target.
            if items - assigned == remaining {
                assigned += remaining;
                res[1] += remaining;
            }
        }

        res
    }

    /// Maps period error ranks to residual widths.
    ///
    /// `upstream_width_map` selects the v0.8.0 map used by the beam path,
    /// including its all-1-bit and 7/8-bit special cases. The fast path keeps
    /// the clamp-based map it has always used so its output is unchanged.
    #[allow(clippy::too_many_arguments)]
    fn choose_residual_len_from_errors(
        vbr_target_bitrate: f32,
        distribution: [f32; 6],
        scale_factor_frames: u8,
        upstream_width_map: bool,
        input_len: usize,
        errors: &[u64],
        scratch_indices: &mut Vec<u16>,
        residual_sizes: &mut Vec<u8>,
    ) {
        // we need to ensure that last partial frames are not touched (it would debalance the frame size)
        let sortable_items = input_len / scale_factor_frames as usize;

        residual_sizes.clear();
        residual_sizes.resize(errors.len(), 0);

        // Below one bit per sample every period gets the minimum width.
        if upstream_width_map && vbr_target_bitrate < 1.0 {
            residual_sizes.fill(1);
            return;
        }

        scratch_indices.clear();
        scratch_indices.extend(0..sortable_items as u16);
        scratch_indices.sort_unstable_by(|&a, &b| errors[a as usize].cmp(&errors[b as usize]));

        // From seven bits up only the 7 and 8 bit widths are used, split by
        // error rank, so no period leaves the representable range.
        if upstream_width_map && vbr_target_bitrate >= 7.0 {
            let high_items = ((vbr_target_bitrate + 0.05 - 7.0).clamp(0.0, 1.0)
                * sortable_items as f32)
                .round() as usize;
            residual_sizes.fill(7);
            for &index in scratch_indices.iter().rev().take(high_items) {
                residual_sizes[index as usize] = 8;
            }
            return;
        }

        let interpolate = if upstream_width_map {
            Self::interpolate_distribution_proportional
        } else {
            Self::interpolate_distribution_floored
        };
        let [minus_one_items, _, plus_one_items, plus_two_items] =
            interpolate(distribution, sortable_items, vbr_target_bitrate);

        let base_residual_bits = Self::base_residual_bits(vbr_target_bitrate);

        residual_sizes.fill(base_residual_bits);

        for index in scratch_indices.iter().take(minus_one_items) {
            residual_sizes[*index as usize] =
                Self::clamp_residual_bits(base_residual_bits.saturating_sub(1));
        }

        for index in scratch_indices[(sortable_items - plus_two_items - plus_one_items)..]
            .iter()
            .take(plus_one_items)
        {
            residual_sizes[*index as usize] =
                Self::clamp_residual_bits(base_residual_bits.saturating_add(1));
        }

        for index in scratch_indices[sortable_items - plus_two_items..]
            .iter()
            .take(plus_two_items)
        {
            residual_sizes[*index as usize] =
                Self::clamp_residual_bits(base_residual_bits.saturating_add(2));
        }
    }

    fn analyze(&mut self, input_slice: &[i16], residual_bits: &mut Vec<u8>) {
        // Periods are ranked at the base width they will be encoded with.
        // Upstream analyses at base + 1; this crate measured 0.1-0.9 dB better
        // SNR at the base width (and upstream's choice would panic with
        // SeaResidualSize::from(9) once the target reaches 8).
        let analyze_residual_size =
            SeaResidualSize::from(Self::base_residual_bits(self.vbr_target_bitrate));

        let slice_size = self.scale_factor_frames as usize * self.channels;

        // Backup LMS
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

        // Restore LMS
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

    /// Greedy encode of one period followed by the upstream v0.8.0 beam
    /// refinement per channel. The running LMS state lives in
    /// `scratch.period_lms` so a refined path can replace the greedy one.
    #[allow(clippy::too_many_arguments)]
    fn refine_period_with_beam(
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

        if scratch.period_lms.is_empty() {
            scratch.period_lms.clone_from(&base_encoder.lms);
        }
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

#[cfg(test)]
mod tests {
    use super::VbrEncoder;
    use crate::sea::codec::{
        common::SeaEncoderTrait,
        file::{ActiveEncoder, SeaFile, SeaFileHeader},
    };
    use crate::sea::encoder::EncoderSettings;

    fn header() -> SeaFileHeader {
        SeaFileHeader {
            version: 1,
            channels: 1,
            chunk_size: 0,
            frames_per_chunk: 480,
            sample_rate: 48_000,
        }
    }

    fn synthetic_frame() -> [i16; 480] {
        let mut frame = [0i16; 480];
        for (i, sample) in frame.iter_mut().enumerate() {
            let a = ((i as i32 * 73) % 2200) - 1100;
            let b = ((i as i32 * 19) % 500) - 250;
            *sample = (a * 10 + b * 8) as i16;
        }
        frame
    }

    fn vbr_settings(beam_width: u8) -> EncoderSettings {
        EncoderSettings {
            vbr: true,
            vbr_residual_beam_width: beam_width,
            ..EncoderSettings::default()
        }
    }

    fn mean_abs_error(a: &[i16], b: &[i16]) -> u64 {
        a.iter()
            .zip(b.iter())
            .map(|(x, y)| (*x as i32 - *y as i32).unsigned_abs() as u64)
            .sum::<u64>()
            / a.len() as u64
    }

    #[test]
    fn vbr_encoder_emits_residual_size_stream() {
        let settings = vbr_settings(0);
        let mut encoder = VbrEncoder::new(&header(), &settings);
        let input = synthetic_frame();

        let mut scale_factors = Vec::new();
        let mut residuals = Vec::new();
        let mut residual_bits = Vec::new();
        encoder.encode_into(
            &input,
            &mut scale_factors,
            &mut residuals,
            &mut residual_bits,
        );

        assert_eq!(residuals.len(), input.len());
        assert_eq!(
            scale_factors.len(),
            (input.len() / header().channels as usize)
                .div_ceil(settings.scale_factor_frames as usize)
                * header().channels as usize
        );
        assert_eq!(residual_bits.len(), scale_factors.len());
    }

    #[test]
    fn vbr_end_to_end_frame_round_trip() {
        let input = synthetic_frame();

        let mut encoder_file = SeaFile::new(header(), &vbr_settings(0)).unwrap();
        let mut encoded_frame = Vec::new();
        encoder_file.make_chunk(&input, &mut encoded_frame).unwrap();

        let mut decoder_file = SeaFile::new_for_decoding(encoder_file.header.clone()).unwrap();
        let mut decoded = [0i16; 480];
        decoder_file
            .samples_from_frame(&encoded_frame, &mut decoded)
            .unwrap();

        let mae = mean_abs_error(&input, &decoded);
        assert!(mae <= 2500, "mae too high: {mae}");
    }

    fn fnv1a(bytes: &[u8]) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for &byte in bytes {
            hash ^= byte as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash
    }

    /// With the default effort the fast encoder must keep producing exactly
    /// the chunks it produced before the v0.8.0 port. The hashes are FNV-1a
    /// over the chunk encoded from `synthetic_frame()` by master (4f09504)
    /// at each residual width; 7.8 and 8.0 are included because upstream's
    /// 7/8-bit width map would reallocate periods there.
    #[test]
    fn fast_mode_matches_master_output_byte_for_byte() {
        let expected: [(f32, usize, u64); 6] = [
            (2.0, 121, 0x3a8a_8066_3f3d_9e44),
            (3.0, 181, 0xaaa9_29a6_1297_ec26),
            (5.0, 301, 0x4414_bcf8_4c28_909c),
            (7.0, 421, 0xdbe9_d1bd_9c42_7b40),
            (7.8, 471, 0x99d2_8ca2_a691_837f),
            (8.0, 481, 0x5714_b470_08d8_4989),
        ];
        let input = synthetic_frame();

        for (residual_bits, chunk_size, hash) in expected {
            let settings = EncoderSettings {
                vbr: true,
                residual_bits,
                ..EncoderSettings::default()
            };
            let mut encoder_file = SeaFile::new(header(), &settings).unwrap();
            let mut encoded = Vec::new();
            encoder_file.make_chunk(&input, &mut encoded).unwrap();

            assert_eq!(encoded.len(), chunk_size, "bits={residual_bits}");
            assert_eq!(fnv1a(&encoded), hash, "bits={residual_bits}");
        }
    }

    #[test]
    fn beam_effort_levels_keep_legacy_chunk_format_and_decode() {
        let input = synthetic_frame();

        for beam_width in [1u8, 2, 3, 4, 5, 6, 200] {
            let mut encoder_file = SeaFile::new(header(), &vbr_settings(beam_width)).unwrap();
            let mut encoded_frame = Vec::new();
            encoder_file.make_chunk(&input, &mut encoded_frame).unwrap();

            // VBR chunk type byte and the full-chunk size assertion inside
            // make_chunk both hold for every effort level.
            assert_eq!(encoded_frame[0], 0x02, "beam_width={beam_width}");

            let mut decoder_file = SeaFile::new_for_decoding(encoder_file.header.clone()).unwrap();
            let mut decoded = [0i16; 480];
            decoder_file
                .samples_from_frame(&encoded_frame, &mut decoded)
                .unwrap();

            let mae = mean_abs_error(&input, &decoded);
            assert!(mae <= 2500, "mae too high: {mae} (beam_width={beam_width})");
        }
    }

    /// Encoder-side LMS weights are serialised as `i16` in every chunk
    /// header, so a weight leaving that range would silently desynchronise the
    /// decoder. Full-scale input at the lowest and highest widths must keep a
    /// comfortable margin, in fast mode and in beam mode alike.
    #[test]
    fn lms_weights_stay_within_i16_on_worst_case_signals() {
        fn square(n: usize) -> Vec<i16> {
            (0..n)
                .map(|i| if (i / 24) % 2 == 0 { 32_000 } else { -32_000 })
                .collect()
        }
        fn sweep(n: usize) -> Vec<i16> {
            let mut phase = 0.0f64;
            let seconds = n as f64 / 48_000.0;
            (0..n)
                .map(|i| {
                    let t = i as f64 / 48_000.0;
                    // 100 Hz -> 4 kHz across the whole probe.
                    let f = 100.0 * (40f64.powf(t / seconds));
                    phase += 2.0 * std::f64::consts::PI * f / 48_000.0;
                    (phase.sin() * 32_000.0) as i16
                })
                .collect()
        }
        let signals: [(&str, Vec<i16>); 2] = [
            ("square32000", square(480 * 50)),
            ("loud_sweep", sweep(480 * 50)),
        ];
        for (name, signal) in signals {
            let (frames, _) = signal.as_chunks::<480>();
            for residual_bits in [2.0f32, 8.0] {
                for vbr_residual_beam_width in [0u8, 6] {
                    let settings = EncoderSettings {
                        vbr: true,
                        residual_bits,
                        vbr_residual_beam_width,
                        ..EncoderSettings::default()
                    };
                    let mut encoder_file = SeaFile::new(header(), &settings).unwrap();
                    let (mut min_weight, mut max_weight) = (i32::MAX, i32::MIN);
                    for frame in frames {
                        let mut encoded = Vec::new();
                        encoder_file.make_chunk(frame, &mut encoded).unwrap();
                        let ActiveEncoder::Vbr(vbr) = encoder_file.encoder.as_ref().unwrap() else {
                            panic!("expected VBR encoder");
                        };
                        for weight in vbr.get_lms().iter().flat_map(|lms| lms.weights) {
                            min_weight = min_weight.min(weight);
                            max_weight = max_weight.max(weight);
                        }
                    }
                    assert!(
                        min_weight >= i16::MIN as i32 && max_weight <= i16::MAX as i32,
                        "{name} bits={residual_bits} beam={vbr_residual_beam_width}: weights [{min_weight}, {max_weight}] leave i16"
                    );
                }
            }
        }
    }
    /// Short periods are shorter than the beam's fixed-size result arrays.
    /// Silence makes the greedy path win, which exercises the fallback copy
    /// that used to read past the greedy buffer (upstream has the same bug).
    #[test]
    fn short_periods_round_trip_through_the_beam_fallback() {
        for vbr_residual_beam_width in [1u8, 6] {
            let settings = EncoderSettings {
                vbr: true,
                residual_bits: 5.0,
                scale_factor_frames: 10,
                vbr_residual_beam_width,
                ..EncoderSettings::default()
            };
            for input in [[0i16; 480], synthetic_frame()] {
                let mut encoder_file = SeaFile::new(header(), &settings).unwrap();
                let mut encoded = Vec::new();
                encoder_file.make_chunk(&input, &mut encoded).unwrap();
                assert_eq!(encoded[0], 0x02);

                let mut decoder_file =
                    SeaFile::new_for_decoding(encoder_file.header.clone()).unwrap();
                let mut decoded = [0i16; 480];
                decoder_file
                    .samples_from_frame(&encoded, &mut decoded)
                    .unwrap();
                assert!(mean_abs_error(&input, &decoded) <= 2500, "mae too high");
            }
        }
    }

    /// Periods longer than the beam can trace keep the scalar pass with the
    /// non-fast scoring and width map; the chunk must stay valid.
    #[test]
    fn long_periods_fall_back_to_scalar_encode() {
        let settings = EncoderSettings {
            vbr: true,
            residual_bits: 5.0,
            scale_factor_frames: 40,
            vbr_residual_beam_width: 4,
            ..EncoderSettings::default()
        };
        let input = synthetic_frame();
        let mut encoder_file = SeaFile::new(header(), &settings).unwrap();
        let mut encoded = Vec::new();
        encoder_file.make_chunk(&input, &mut encoded).unwrap();
        assert_eq!(encoded[0], 0x02);

        let mut decoder_file = SeaFile::new_for_decoding(encoder_file.header.clone()).unwrap();
        let mut decoded = [0i16; 480];
        decoder_file
            .samples_from_frame(&encoded, &mut decoded)
            .unwrap();
        assert!(mean_abs_error(&input, &decoded) <= 2500, "mae too high");
    }

    /// Pins the beam output for one frame so a regression that silently
    /// disables the refinement (every other test still passes without it)
    /// is caught. Width 2 at 5 bits; the fast hash for the same input is in
    /// fast_mode_matches_master_output_byte_for_byte.
    #[test]
    fn beam_effort_changes_output_and_matches_golden() {
        let input = synthetic_frame();
        let settings = EncoderSettings {
            vbr: true,
            residual_bits: 5.0,
            vbr_residual_beam_width: 2,
            ..EncoderSettings::default()
        };
        let mut encoder_file = SeaFile::new(header(), &settings).unwrap();
        let mut encoded = Vec::new();
        encoder_file.make_chunk(&input, &mut encoded).unwrap();

        assert_eq!(encoded.len(), 298);
        assert_ne!(
            fnv1a(&encoded),
            0x4414_bcf8_4c28_909c,
            "beam output equals fast output"
        );
        assert_eq!(
            fnv1a(&encoded),
            0x15c0_970b_68cc_ff8f,
            "beam output changed"
        );

        let mut decoder_file = SeaFile::new_for_decoding(encoder_file.header.clone()).unwrap();
        let mut decoded = [0i16; 480];
        decoder_file
            .samples_from_frame(&encoded, &mut decoded)
            .unwrap();
        assert!(mean_abs_error(&input, &decoded) <= 2500);
    }

    /// Across many chunks the refined encoder must decode with materially
    /// less error than the fast one on the same input. A broken LMS hand-off
    /// between periods or chunks shows up here as a large error, and a
    /// disabled beam shows up as "no better than fast".
    #[test]
    fn beam_refinement_improves_multi_chunk_decoded_error() {
        fn decoded_sse(vbr_residual_beam_width: u8) -> u64 {
            let settings = EncoderSettings {
                vbr: true,
                residual_bits: 5.0,
                vbr_residual_beam_width,
                ..EncoderSettings::default()
            };
            let mut encoder_file = SeaFile::new(header(), &settings).unwrap();
            let mut decoder_file = None;
            let mut decoded = [0i16; 480];
            let mut sse = 0u64;
            for chunk in 0..64 {
                let mut frame = [0i16; 480];
                for (i, sample) in frame.iter_mut().enumerate() {
                    let t = (chunk * 480 + i) as f32;
                    *sample = ((t * 0.05 + (t * 0.013).sin() * 3.0).sin() * 12_000.0) as i16;
                }
                let mut encoded = Vec::new();
                encoder_file.make_chunk(&frame, &mut encoded).unwrap();
                let decoder = decoder_file.get_or_insert_with(|| {
                    SeaFile::new_for_decoding(encoder_file.header.clone()).unwrap()
                });
                decoder.samples_from_frame(&encoded, &mut decoded).unwrap();
                sse += frame
                    .iter()
                    .zip(decoded.iter())
                    .map(|(a, b)| (*a as i64 - *b as i64).pow(2) as u64)
                    .sum::<u64>();
            }
            sse
        }

        let fast = decoded_sse(0);
        let refined = decoded_sse(4);
        // 1.5x in SSE is 1.8 dB; the measured margin at width 4 is about
        // 2.8 dB, so a disabled beam (1.0x) and a broken LMS hand-off (>1x)
        // both fail here.
        assert!(
            refined * 3 < fast * 2,
            "beam sse {refined} should be well below fast sse {fast}"
        );
    }

    /// Floor division, matching Python's double-slash operator, which was
    /// used to generate the golden hashes for this signal outside Rust.
    fn floor_div(a: i64, b: i64) -> i64 {
        let q = a / b;
        if a % b != 0 && (a < 0) != (b < 0) {
            q - 1
        } else {
            q
        }
    }

    /// Integer-only deterministic signal (500 Hz triangle + LCG noise with a
    /// per-chunk gain step) so the exact bytes can be reproduced outside Rust.
    fn multichunk_signal(chunks: usize) -> Vec<i16> {
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        (0..480 * chunks)
            .map(|i| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let noise = floor_div((state >> 48) as i64 - 32_768, 16);
                let p = (i % 96) as i64;
                let triangle = if p < 48 { p * 250 } else { (96 - p) * 250 } - 6000;
                let gain = [1i64, 0, 3, 2][(i / 480) % 4];
                floor_div((triangle + noise) * gain, 3) as i16
            })
            .collect()
    }

    /// Fast mode across many chunks: the LMS hand-off between chunks and the
    /// per-chunk width map must keep producing master's exact byte stream.
    /// Hashes are FNV-1a over all 32 chunks, from master (4f09504).
    #[test]
    fn fast_mode_matches_master_across_chunks() {
        let signal = multichunk_signal(32);
        let expected: [(f32, u64); 4] = [
            (3.0, 0x9bbb_5307_00ff_caac),
            (5.0, 0xc038_08d9_7658_9fae),
            (7.8, 0xe31a_0856_9734_594b),
            (8.0, 0x67f6_611a_ec7e_b31d),
        ];
        for (residual_bits, hash) in expected {
            let settings = EncoderSettings {
                vbr: true,
                residual_bits,
                ..EncoderSettings::default()
            };
            let mut encoder_file = SeaFile::new(header(), &settings).unwrap();
            let mut stream = Vec::new();
            for frame in signal.as_chunks::<480>().0 {
                let mut encoded = Vec::new();
                encoder_file.make_chunk(frame, &mut encoded).unwrap();
                stream.extend_from_slice(&encoded);
            }
            assert_eq!(fnv1a(&stream), hash, "bits={residual_bits}");
        }
    }
}
