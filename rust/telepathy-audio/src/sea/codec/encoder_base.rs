use super::{
    common::{SeaResidualSize, clamp_i16},
    dqt::SeaDequantTab,
    lms::SeaLMS,
    qt::SeaQuantTab,
};

pub struct EncoderBase {
    channels: usize,
    scale_factor_bits: usize,

    current_residuals: Vec<u8>,
    prev_scalefactor: Vec<i32>,
    best_residual_bits: Vec<u8>,
    dequant_tab: SeaDequantTab,
    quant_tab: SeaQuantTab,
    pub lms: Vec<SeaLMS>,
}

impl EncoderBase {
    pub fn new(channels: usize, scale_factor_bits: usize) -> Self {
        Self {
            channels,
            scale_factor_bits,

            current_residuals: Vec::new(),
            prev_scalefactor: vec![0; channels],
            best_residual_bits: Vec::new(),
            dequant_tab: SeaDequantTab::init(scale_factor_bits),
            quant_tab: SeaQuantTab::init(),
            lms: SeaLMS::init_vec(channels as u32),
        }
    }

    /// Prepares the predictors for the next chunk and returns the state its header
    /// must carry.
    pub fn begin_chunk(&mut self) -> &Vec<SeaLMS> {
        self.lms.iter_mut().for_each(SeaLMS::limit_weights);
        &self.lms
    }

    /// Full scale-factor search with the historical LMS-stability penalty.
    /// Used by CBR and by the fast VBR encode pass.
    pub fn get_residuals_for_chunk(
        &mut self,
        samples: &[i16],
        residual_size: &[SeaResidualSize],
        scale_factors: &mut [u8],
        residuals: &mut [u8],
        ranks: &mut [u64],
    ) {
        self.get_residuals_for_chunk_with_limit::<false>(
            samples,
            residual_size,
            scale_factors,
            residuals,
            ranks,
            1usize << self.scale_factor_bits,
            false,
        );
    }

    /// Two-candidate search scored by decoded-sample SSE alone.
    /// Used by the fast VBR analysis pass.
    pub fn get_residuals_for_chunk_fast(
        &mut self,
        samples: &[i16],
        residual_size: &[SeaResidualSize],
        scale_factors: &mut [u8],
        residuals: &mut [u8],
        ranks: &mut [u64],
    ) {
        self.get_residuals_for_chunk_with_limit::<false>(
            samples,
            residual_size,
            scale_factors,
            residuals,
            ranks,
            2,
            true,
        );
    }

    /// Full scale-factor search scored by decoded-sample SSE alone, which the
    /// beam search compares with its own. It has the overflow guards the beam
    /// relies on.
    pub fn get_residuals_for_chunk_exact_sse(
        &mut self,
        samples: &[i16],
        residual_size: &[SeaResidualSize],
        scale_factors: &mut [u8],
        residuals: &mut [u8],
        ranks: &mut [u64],
    ) {
        self.get_residuals_for_chunk_with_limit::<true>(
            samples,
            residual_size,
            scale_factors,
            residuals,
            ranks,
            1usize << self.scale_factor_bits,
            true,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn get_residuals_for_chunk_with_limit<const GUARD: bool>(
        &mut self,
        samples: &[i16],
        residual_size: &[SeaResidualSize],
        scale_factors: &mut [u8],
        residuals: &mut [u8],
        ranks: &mut [u64],
        max_candidates: usize,
        skip_penalty: bool,
    ) {
        self.best_residual_bits
            .resize(samples.len() / self.channels, 0);
        self.current_residuals
            .resize(self.best_residual_bits.len(), 0);

        for channel_offset in 0..self.channels {
            let (dqt, dqt_stride) = self
                .dequant_tab
                .get_dqt(residual_size[channel_offset] as usize);

            let scalefactor_reciprocals = self
                .dequant_tab
                .get_scalefactor_reciprocals(residual_size[channel_offset] as usize);

            let (best_rank, best_lms, best_scalefactor) =
                get_residuals_with_scalefactor_limit::<GUARD>(
                    self.scale_factor_bits,
                    self.channels,
                    dqt,
                    dqt_stride,
                    scalefactor_reciprocals,
                    &samples[channel_offset..],
                    self.prev_scalefactor[channel_offset],
                    &self.lms[channel_offset],
                    residual_size[channel_offset],
                    max_candidates,
                    skip_penalty,
                    &self.quant_tab,
                    &mut self.best_residual_bits,
                    &mut self.current_residuals,
                );

            self.prev_scalefactor[channel_offset] = best_scalefactor;
            self.lms[channel_offset] = best_lms;

            scale_factors[channel_offset] = best_scalefactor as u8;
            ranks[channel_offset] = best_rank;

            interleave_channel(
                self.channels,
                channel_offset,
                &self.best_residual_bits,
                residuals,
            );
        }
    }
}

#[inline(always)]
pub fn sea_div(v: i32, scalefactor_reciprocal: i64) -> i32 {
    let n = (v as i64 * scalefactor_reciprocal + (1 << 15)) >> 16;
    (n + (v.signum() as i64 - n.signum())) as i32
}

/// Returns `None` if a running sum would overflow the decoder's `i32` arithmetic,
/// even if the final sum fits.
#[inline]
fn lms_prediction(lms: &SeaLMS) -> Option<i32> {
    lms.weights
        .iter()
        .zip(lms.history)
        .try_fold(0i32, |sum, (&weight, history)| {
            sum.checked_add(weight.checked_mul(history)?)
        })
        .map(|sum| sum >> 13)
}

/// A weight outside the `i16` range is limited at the next chunk, which the beam
/// search cannot foresee. It rejects such a path instead.
#[inline]
fn lms_update_is_safe(lms: &SeaLMS, residual: i32) -> bool {
    let delta = residual >> 4;
    lms.history
        .iter()
        .zip(lms.weights)
        .all(|(&history, weight)| {
            let adjustment = if history < 0 { -delta } else { delta };
            weight
                .checked_add(adjustment)
                .is_some_and(|next| (i16::MIN as i32..=i16::MAX as i32).contains(&next))
        })
}

/// `GUARD` enables the overflow checks for the beam search. The fast VBR and CBR
/// paths skip them for speed. Their weights can leave the `i16` range within a chunk,
/// where the decoder follows them, and `begin_chunk` brings them back.
#[allow(clippy::too_many_arguments)]
fn calculate_residuals<const GUARD: bool>(
    channels: usize,
    dequant_tab: &[i32],
    dqt_stride: usize,
    samples: &[i16],
    scalefactor: i32,
    lms: &mut SeaLMS,
    best_rank: u64,
    residual_size: SeaResidualSize,
    scalefactor_reciprocals: &[i32],
    skip_penalty: bool,
    quant_tab: &SeaQuantTab,
    current_residuals: &mut [u8],
) -> u64 {
    let mut current_rank: u64 = 0;

    let clamp_limit = residual_size.to_binary_combinations() as i32;
    let quant_tab_offset = clamp_limit + quant_tab.offsets[residual_size as usize] as i32;

    for (index, sample_i16) in samples.iter().step_by(channels).enumerate() {
        let sample = *sample_i16 as i32;
        let predicted = if GUARD {
            let Some(predicted) = lms_prediction(lms) else {
                return u64::MAX;
            };
            predicted
        } else {
            lms.predict()
        };
        let residual = sample - predicted;
        let scaled = sea_div(
            residual,
            scalefactor_reciprocals[scalefactor as usize] as i64,
        );
        let clamped = scaled.clamp(-clamp_limit, clamp_limit);
        let quantized = quant_tab.quant_tab[(quant_tab_offset + clamped) as usize];

        let dequantized = dequant_tab[scalefactor as usize * dqt_stride + quantized as usize];
        let reconstructed = clamp_i16(predicted + dequantized);

        let error: i64 = sample as i64 - reconstructed as i64;
        let error_sq = error.pow(2) as u64;

        current_rank += if skip_penalty {
            error_sq
        } else {
            error_sq + lms.get_weights_penalty()
        };
        if current_rank > best_rank {
            break;
        }

        if GUARD && !lms_update_is_safe(lms, dequantized) {
            return u64::MAX;
        }
        lms.update(reconstructed, dequantized);
        current_residuals[index] = quantized;
    }

    current_rank
}

#[allow(clippy::too_many_arguments)]
fn get_residuals_with_scalefactor_limit<const GUARD: bool>(
    scale_factor_bits: usize,
    channels: usize,
    dequant_tab: &[i32],
    dqt_stride: usize,
    scalefactor_reciprocals: &[i32],
    samples: &[i16],
    prev_scalefactor: i32,
    ref_lms: &SeaLMS,
    residual_size: SeaResidualSize,
    max_candidates: usize,
    skip_penalty: bool,
    quant_tab: &SeaQuantTab,
    best_residual_bits: &mut [u8],
    current_residuals: &mut [u8],
) -> (u64, SeaLMS, i32) {
    let mut best_rank: u64 = u64::MAX;

    let mut best_lms = SeaLMS::new();
    let mut best_scalefactor: i32 = 0;

    let mut current_lms: SeaLMS = ref_lms.clone();

    let scalefactor_end = 1_i32 << scale_factor_bits;
    let candidate_count = max_candidates.min(scalefactor_end as usize);

    for sfi in 0..candidate_count {
        let scalefactor = ((sfi as i32) + prev_scalefactor) % scalefactor_end;
        if sfi != 0 {
            current_lms.clone_from(ref_lms);
        }

        let current_rank = calculate_residuals::<GUARD>(
            channels,
            dequant_tab,
            dqt_stride,
            samples,
            scalefactor,
            &mut current_lms,
            best_rank,
            residual_size,
            scalefactor_reciprocals,
            skip_penalty,
            quant_tab,
            current_residuals,
        );

        if current_rank < best_rank {
            best_rank = current_rank;
            best_residual_bits[..current_residuals.len()].clone_from_slice(current_residuals);
            best_lms.clone_from(&current_lms);
            best_scalefactor = scalefactor;
        }
    }

    if GUARD && best_rank == u64::MAX {
        // The guards refused every scale factor. The decoder wraps the same way, so an
        // unguarded result still decodes to what is encoded here.
        return get_residuals_with_scalefactor_limit::<false>(
            scale_factor_bits,
            channels,
            dequant_tab,
            dqt_stride,
            scalefactor_reciprocals,
            samples,
            prev_scalefactor,
            ref_lms,
            residual_size,
            max_candidates,
            skip_penalty,
            quant_tab,
            best_residual_bits,
            current_residuals,
        );
    }

    (best_rank, best_lms, best_scalefactor)
}

#[inline(always)]
fn interleave_channel(channels: usize, channel_offset: usize, src: &[u8], dst: &mut [u8]) {
    if channels == 1 {
        dst[..src.len()].copy_from_slice(src);
        return;
    }

    for i in 0..src.len() {
        dst[i * channels + channel_offset] = src[i];
    }
}

#[cfg(test)]
mod tests {
    use super::{EncoderBase, lms_prediction, lms_update_is_safe};
    use crate::sea::codec::{common::SeaResidualSize, lms::SeaLMS};

    #[test]
    fn prediction_guard_mirrors_the_decoder_i32_loop() {
        // The running sum overflows i32 on the second term even though the
        // final sum fits; the decoder's i32 loop would wrap here.
        let overflowing = SeaLMS {
            history: [-32768; 4],
            weights: [-32768, -32768, 32767, 0],
        };
        assert_eq!(lms_prediction(&overflowing), None);

        // On an ordinary trajectory the guard agrees with SeaLMS::predict
        // and never rejects the update the encoder wants to make.
        let mut tracked = SeaLMS::init_vec(1).pop().unwrap();
        for sample in [1200i16, -300, 900, -1100, 700, -50, 400, -800] {
            let predicted = lms_prediction(&tracked).unwrap();
            assert_eq!(predicted, tracked.predict());
            let residual = sample as i32 - predicted;
            assert!(lms_update_is_safe(&tracked, residual));
            tracked.update(sample, residual);
        }
    }

    #[test]
    fn update_guard_keeps_weights_inside_the_serialized_range() {
        let at_ceiling = SeaLMS {
            history: [1; 4],
            weights: [i16::MAX as i32; 4],
        };
        assert!(!lms_update_is_safe(&at_ceiling, 16));

        // -32768 is a representable weight; a guard written as abs() <= 32767
        // would wrongly reject it.
        let at_floor = SeaLMS {
            history: [1; 4],
            weights: [i16::MIN as i32; 4],
        };
        assert!(lms_update_is_safe(&at_floor, 16));
    }
    /// A weight moves with the sign of its sample, and a silent one counts as positive.
    #[test]
    fn update_guard_follows_the_direction_of_each_weight() {
        for (history, weight, residual, safe) in [
            (1, i16::MAX, 16, false),
            (1, i16::MAX, -16, true),
            (0, i16::MAX, 16, false),
            (0, i16::MIN, -16, false),
            (-1, i16::MAX, 16, true),
            (-1, i16::MAX, -16, false),
            (-1, i16::MIN, 16, false),
            // Residuals below 16 do not move a weight.
            (1, i16::MAX, 15, true),
        ] {
            let lms = SeaLMS {
                history: [history; 4],
                weights: [weight as i32; 4],
            };
            assert_eq!(
                lms_update_is_safe(&lms, residual),
                safe,
                "history {history}, weight {weight}, residual {residual}"
            );
        }
    }

    /// From weights at the ceiling, only a coarse fit stays in range, so the searches differ.
    #[test]
    fn only_the_guarded_search_keeps_the_weights_in_range() {
        type Search =
            fn(&mut EncoderBase, &[i16], &[SeaResidualSize], &mut [u8], &mut [u8], &mut [u64]);
        let search = |search: Search| {
            let mut encoder = EncoderBase::new(1, 4);
            encoder.lms[0] = SeaLMS {
                history: [0; 4],
                weights: [i16::MAX as i32; 4],
            };
            let mut rank = [0];
            search(
                &mut encoder,
                &[1_000],
                &[SeaResidualSize::Three],
                &mut [0],
                &mut [0],
                &mut rank,
            );
            let highest = encoder.lms[0].weights.into_iter().max().unwrap();
            (rank[0], highest)
        };

        let (free_rank, free_weight) = search(EncoderBase::get_residuals_for_chunk);
        let (guarded_rank, guarded_weight) = search(EncoderBase::get_residuals_for_chunk_exact_sse);

        assert!(free_weight > i16::MAX as i32, "{free_weight}");
        assert!(guarded_weight <= i16::MAX as i32, "{guarded_weight}");
        assert!(free_rank < u64::MAX && guarded_rank < u64::MAX);
    }
}
