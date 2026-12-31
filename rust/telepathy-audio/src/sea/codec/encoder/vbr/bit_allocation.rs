//! Divides the bits of a chunk between its periods.

use super::VbrEncoder;
use crate::sea::codec::lms::LMS_LEN;
use crate::sea::encoder::EncoderSettings;

impl VbrEncoder {
    fn clamp_residual_bits(bits: u8) -> u8 {
        bits.clamp(1, 8)
    }

    pub(super) fn base_residual_bits(vbr_target_bitrate: f32) -> u8 {
        Self::clamp_residual_bits(vbr_target_bitrate as u8)
    }

    pub(super) fn get_normalized_vbr_bitrate(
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

        // With short periods the side data can cost more than the whole budget.
        vbr_bitrate.max(0.0)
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

    /// Upstream v0.8.0 split, which its rate corrections were tuned against. A
    /// remainder of two or more can also land on target+1.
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

    /// `upstream_width_map` selects the v0.8.0 map for the beam path. The fast
    /// path keeps its older map so that its output is unchanged.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn choose_residual_len_from_errors(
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
}
