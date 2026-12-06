//! Bounded residual-path beam search used by the non-fast VBR effort levels.
//!
//! Ported from upstream sea-codec v0.8.0 (`src/codec/encoder_vbr_beam.rs`),
//! adapted to this crate's flat dequant table (`SeaDequantTab::get_dqt`
//! returns one slice plus a stride instead of a vector of vectors).

use super::{
    common::clamp_i16,
    dqt::SeaDequantTab,
    lms::{LMS_LEN, SeaLMS},
};

const MAX_RESIDUAL_BEAM_WIDTH: usize = crate::sea::encoder::MAX_VBR_EFFORT as usize;
/// Longest period (in frames) the beam can trace back. Encoders configured
/// with a larger `scale_factor_frames` fall back to the scalar encode pass.
pub(super) const MAX_PERIOD_FRAMES: usize = 20;
const ADAPTIVE_SECOND_FACTOR_GAP_PERCENT: u64 = 25;

#[derive(Clone)]
struct ResidualPath {
    error: u64,
    lms: SeaLMS,
    trace: u16,
    symbol: usize,
}

#[derive(Clone, Copy)]
struct TraceNode {
    parent: u16,
    symbol: u8,
}

pub(super) struct BeamPeriod<'a> {
    pub(super) input: &'a [i16],
    pub(super) frames: usize,
    pub(super) channel: usize,
    pub(super) initial_lms: &'a SeaLMS,
    pub(super) fallback_lms: &'a SeaLMS,
    pub(super) fallback_residuals: &'a [u8],
}

/// Bounded residual-path refinement used by non-fast VBR effort levels.
pub(super) struct ResidualBeamSearch {
    channels: usize,
    scale_factor_bits: usize,
    residual_beam_width: usize,
    dequant: SeaDequantTab,
}

impl ResidualBeamSearch {
    pub(super) fn new(channels: usize, scale_factor_bits: usize, beam_width: usize) -> Self {
        Self {
            channels,
            scale_factor_bits,
            residual_beam_width: beam_width.clamp(1, MAX_RESIDUAL_BEAM_WIDTH),
            dequant: SeaDequantTab::init(scale_factor_bits),
        }
    }

    /// Dequantised levels of a single scale factor as one contiguous row.
    #[inline]
    fn levels<'a>(&self, flat: &'a [i32], stride: usize, factor: usize) -> &'a [i32] {
        &flat[factor * stride..(factor + 1) * stride]
    }

    pub(super) fn refine_period(
        &self,
        period: &BeamPeriod,
        factor: usize,
        width: usize,
    ) -> (u64, SeaLMS, [u8; MAX_PERIOD_FRAMES]) {
        let (flat, stride) = self.dequant.get_dqt(width);
        let levels = self.levels(flat, stride, factor);

        let mut paths: [Option<ResidualPath>; MAX_RESIDUAL_BEAM_WIDTH] =
            core::array::from_fn(|_| None);
        paths[0] = Some(ResidualPath {
            error: 0,
            lms: period.initial_lms.clone(),
            trace: u16::MAX,
            symbol: 0,
        });
        let mut path_count = 1;

        let mut trace = [TraceNode {
            parent: u16::MAX,
            symbol: 0,
        }; MAX_RESIDUAL_BEAM_WIDTH * 2 * MAX_PERIOD_FRAMES];
        let mut trace_count = 0;

        for frame in 0..period.frames {
            let sample = period.input[frame * self.channels + period.channel];

            let mut candidates: [Option<ResidualPath>; MAX_RESIDUAL_BEAM_WIDTH * 2] =
                core::array::from_fn(|_| None);
            let mut candidate_count = 0;

            for path in paths[..path_count].iter().flatten() {
                let Some(prediction) = Self::safe_predict(&path.lms) else {
                    continue;
                };
                let nearest = Self::nearest_two_symbols(levels, prediction, sample);

                for (error, symbol, reconstructed, decoded) in nearest.into_iter().flatten() {
                    let mut next = path.clone();
                    next.error = next.error.saturating_add(error);

                    if !Self::safe_update(&mut next.lms, reconstructed, decoded) {
                        continue;
                    }

                    trace[trace_count] = TraceNode {
                        parent: path.trace,
                        symbol: symbol as u8,
                    };
                    next.trace = trace_count as u16;
                    trace_count += 1;
                    next.symbol = symbol;

                    candidates[candidate_count] = Some(next);
                    candidate_count += 1;
                }
            }

            paths.fill(None);
            path_count = 0;
            for _ in 0..self.residual_beam_width {
                let mut best: Option<usize> = None;
                for (index, candidate) in candidates[..candidate_count].iter().enumerate() {
                    if candidate.as_ref().is_some_and(|value| {
                        best.is_none_or(|old| {
                            let old = candidates[old].as_ref().unwrap();
                            (value.error, value.symbol) < (old.error, old.symbol)
                        })
                    }) {
                        best = Some(index);
                    }
                }
                let Some(index) = best else {
                    break;
                };
                paths[path_count] = candidates[index].take();
                path_count += 1;
            }
        }

        if let Some(winner) = paths.iter_mut().find_map(|path| {
            path.take()
                .filter(|path| Self::safe_predict(&path.lms).is_some())
        }) {
            let mut residuals = [0u8; MAX_PERIOD_FRAMES];
            let mut node_index = winner.trace as usize;
            for residual in residuals[..period.frames].iter_mut().rev() {
                let node = trace[node_index];
                *residual = node.symbol;
                node_index = node.parent as usize;
            }
            return (winner.error, winner.lms, residuals);
        }

        // No path survived the overflow guards; hand back the scalar result.
        let mut residuals = [0u8; MAX_PERIOD_FRAMES];
        for (frame, residual) in residuals.iter_mut().take(period.frames).enumerate() {
            *residual = period.fallback_residuals[frame * self.channels + period.channel];
        }
        (u64::MAX, period.fallback_lms.clone(), residuals)
    }

    fn factor_sse(
        &self,
        period: &BeamPeriod,
        factor: usize,
        width: usize,
        initial_lms: &SeaLMS,
    ) -> Option<u64> {
        let (flat, stride) = self.dequant.get_dqt(width);
        let levels = self.levels(flat, stride, factor);

        let mut lms = initial_lms.clone();
        let mut error = 0u64;
        for frame in 0..period.frames {
            let prediction = Self::safe_predict(&lms)?;
            let sample = period.input[frame * self.channels + period.channel];
            let nearest = Self::nearest_two_symbols(levels, prediction, sample)[0].unwrap();

            error = error.saturating_add(nearest.0);
            if !Self::safe_update(&mut lms, nearest.2, nearest.3) {
                return None;
            }
        }
        Self::safe_predict(&lms)?;
        Some(error)
    }

    /// Returns the neighbouring scale factor whose greedy SSE is within
    /// `ADAPTIVE_SECOND_FACTOR_GAP_PERCENT` percent of the chosen factor's,
    /// so the caller can refine both and keep the better path.
    pub(super) fn ambiguous_neighbor_factor(
        &self,
        period: &BeamPeriod,
        factor: usize,
        width: usize,
    ) -> Option<usize> {
        let current = self.factor_sse(period, factor, width, period.initial_lms)?;

        let factor_count = 1usize << self.scale_factor_bits;
        let mut second: Option<(usize, u64)> = None;
        for candidate in [
            factor.checked_sub(1),
            (factor + 1 < factor_count).then_some(factor + 1),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(error) = self.factor_sse(period, candidate, width, period.initial_lms)
                && second.is_none_or(|(_, best)| error < best)
            {
                second = Some((candidate, error));
            }
        }

        second.and_then(|(candidate, error)| {
            (error.saturating_sub(current).saturating_mul(100)
                <= current.saturating_mul(ADAPTIVE_SECOND_FACTOR_GAP_PERCENT))
            .then_some(candidate)
        })
    }

    /// Reject speculative paths whose prediction would not fit the decoder's
    /// `i32` arithmetic. The scalar encoder never needs this guard because it
    /// only ever follows the nearest symbol; a beam also sees the second one.
    #[inline(always)]
    fn safe_predict(lms: &SeaLMS) -> Option<i32> {
        // Mirrors the decoder's i32 accumulation term by term, so a running
        // sum that would wrap there is rejected even if the final sum fits.
        lms.weights
            .iter()
            .zip(lms.history)
            .try_fold(0i32, |sum, (&weight, history)| {
                sum.checked_add(weight.checked_mul(history)?)
            })
            .map(|sum| sum >> 13)
    }

    /// Same as `SeaLMS::update`, but refuses to let a weight leave the
    /// `i16` range the chunk header can carry.
    #[inline(always)]
    fn safe_update(lms: &mut SeaLMS, sample: i16, residual: i32) -> bool {
        let delta = residual >> 4;

        let mut weights = lms.weights;
        for (weight, &history) in weights.iter_mut().zip(&lms.history) {
            let adjustment = if history < 0 { -delta } else { delta };
            let next = *weight + adjustment;
            if !(i16::MIN as i32..=i16::MAX as i32).contains(&next) {
                return false;
            }
            *weight = next;
        }
        lms.weights = weights;

        lms.history.copy_within(1.., 0);
        lms.history[LMS_LEN - 1] = sample as i32;
        true
    }

    /// Finds the two nearest decoded residuals. The legacy codebook stores
    /// +/- pairs in ascending magnitude order, allowing an exact small-window
    /// search whenever no decoded value can saturate the reconstructed sample.
    #[inline(always)]
    fn nearest_two_symbols(
        levels: &[i32],
        prediction: i32,
        sample: i16,
    ) -> [Option<(u64, usize, i16, i32)>; 2] {
        let max_magnitude = levels[levels.len() - 2];
        let unclipped = prediction - max_magnitude >= i16::MIN as i32
            && prediction + max_magnitude <= i16::MAX as i32;

        let target = (sample as i32 - prediction).unsigned_abs() as i32;

        // Binary search over the positive magnitudes at even indices.
        let pair_count = levels.len() / 2;
        let mut first = 0usize;
        let mut last = pair_count;
        while first < last {
            let middle = (first + last) / 2;
            if levels[middle * 2] < target {
                first = middle + 1;
            } else {
                last = middle;
            }
        }

        let (start, end) = if unclipped {
            // With no reconstruction clipping, only the magnitudes directly
            // around the insertion point can be among the nearest two.
            (first.saturating_sub(2), (first + 2).min(pair_count))
        } else {
            (0, pair_count)
        };

        let mut nearest: [Option<(u64, usize, i16, i32)>; 2] = [None, None];
        for pair in start..end {
            for symbol in [pair * 2, pair * 2 + 1] {
                let decoded = levels[symbol];
                let reconstructed = clamp_i16(prediction + decoded);
                let difference = sample as i64 - reconstructed as i64;
                let candidate = (
                    (difference * difference) as u64,
                    symbol,
                    reconstructed,
                    decoded,
                );

                if nearest[0]
                    .as_ref()
                    .is_none_or(|best| (candidate.0, candidate.1) < (best.0, best.1))
                {
                    nearest[1] = nearest[0].take();
                    nearest[0] = Some(candidate);
                } else if nearest[1]
                    .as_ref()
                    .is_none_or(|best| (candidate.0, candidate.1) < (best.0, best.1))
                {
                    nearest[1] = Some(candidate);
                }
            }
        }

        nearest
    }
}

#[cfg(test)]
mod tests {
    use super::ResidualBeamSearch;
    use crate::sea::codec::{common::clamp_i16, dqt::SeaDequantTab, lms::SeaLMS};

    fn exhaustive_nearest_two(
        levels: &[i32],
        prediction: i32,
        sample: i16,
    ) -> [Option<(u64, usize, i16, i32)>; 2] {
        let mut nearest: [Option<(u64, usize, i16, i32)>; 2] = [None, None];
        for (symbol, &decoded) in levels.iter().enumerate() {
            let reconstructed = clamp_i16(prediction + decoded);
            let difference = sample as i64 - reconstructed as i64;
            let candidate = (
                (difference * difference) as u64,
                symbol,
                reconstructed,
                decoded,
            );
            if nearest[0]
                .as_ref()
                .is_none_or(|best| (candidate.0, candidate.1) < (best.0, best.1))
            {
                nearest[1] = nearest[0].take();
                nearest[0] = Some(candidate);
            } else if nearest[1]
                .as_ref()
                .is_none_or(|best| (candidate.0, candidate.1) < (best.0, best.1))
            {
                nearest[1] = Some(candidate);
            }
        }
        nearest
    }

    #[test]
    fn nearest_two_symbols_match_exhaustive_search() {
        let dequant = SeaDequantTab::init(4);
        for width in 1..=8 {
            let (flat, stride) = dequant.get_dqt(width);
            for factor in 0..(1 << 4) {
                let levels = &flat[factor * stride..(factor + 1) * stride];
                for prediction in [-40_000, -32_768, -20_000, 0, 20_000, 32_767, 40_000] {
                    for sample in [-32_768, -20_000, -1, 0, 1, 20_000, 32_767] {
                        assert_eq!(
                            ResidualBeamSearch::nearest_two_symbols(levels, prediction, sample),
                            exhaustive_nearest_two(levels, prediction, sample),
                            "width={width}, factor={factor}, prediction={prediction}, sample={sample}",
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn safe_predict_rejects_states_the_decoder_would_overflow() {
        let overflowing = SeaLMS {
            history: [-32768; 4],
            weights: [-32768, -32768, 32767, 0],
        };
        assert_eq!(ResidualBeamSearch::safe_predict(&overflowing), None);

        let sane = SeaLMS::init_vec(1).pop().unwrap();
        assert_eq!(
            ResidualBeamSearch::safe_predict(&sane),
            Some(sane.predict())
        );
    }

    #[test]
    fn safe_update_matches_lms_update_while_in_range() {
        let mut initial = SeaLMS::init_vec(1).pop().unwrap();
        initial.weights = [100, -200, -8192, 16384];
        for residual in [-40_000i32, -2047, -1, 0, 1, 2047, 40_000] {
            let mut safe = initial.clone();
            let mut plain = initial.clone();
            assert!(ResidualBeamSearch::safe_update(&mut safe, 1234, residual));
            plain.update(1234, residual);
            assert_eq!(safe.weights, plain.weights);
            assert_eq!(safe.history, plain.history);
        }

        // A weight already at the i16 ceiling must be refused, not wrapped.
        let mut at_ceiling = SeaLMS::init_vec(1).pop().unwrap();
        at_ceiling.weights = [i16::MAX as i32; 4];
        at_ceiling.history = [1; 4];
        assert!(!ResidualBeamSearch::safe_update(&mut at_ceiling, 0, 16));
        assert_eq!(at_ceiling.weights, [i16::MAX as i32; 4]);
    }
}
