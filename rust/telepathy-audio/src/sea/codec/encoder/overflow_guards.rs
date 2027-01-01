//! Checks for the beam search, which may only take a path that the decoder can follow.

use crate::sea::codec::lms::SeaLMS;

/// Returns `None` if a running sum would overflow the decoder's `i32` arithmetic,
/// even if the final sum fits.
#[inline]
pub(super) fn lms_prediction(lms: &SeaLMS) -> Option<i32> {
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
pub(super) fn lms_update_is_safe(lms: &SeaLMS, residual: i32) -> bool {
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

#[cfg(test)]
mod tests {
    use super::{lms_prediction, lms_update_is_safe};
    use crate::sea::codec::lms::SeaLMS;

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
}
