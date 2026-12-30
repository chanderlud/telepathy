/// Converts a gain in decibels to a linear multiplier.
pub fn db_to_multiplier(db: f32) -> f32 {
    10_f32.powf(db / 20_f32)
}

/// Returns the gain of a level in decibels, or `None` if either is not finite. An infinite
/// gain turns every sample into full-scale noise.
pub fn finite_gain(db: f32) -> Option<f32> {
    let gain = db_to_multiplier(db);
    (db.is_finite() && gain.is_finite()).then_some(gain)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq(a: f32, b: f32, tol: f32) {
        assert!(
            (a - b).abs() <= tol,
            "expected {a} to be within {tol} of {b}"
        );
    }

    #[test]
    fn db_to_multiplier_zero_db() {
        approx_eq(db_to_multiplier(0.0), 1.0, f32::EPSILON * 4.0);
    }

    #[test]
    fn only_a_finite_level_with_a_finite_gain_has_one() {
        assert_eq!(finite_gain(0.0), Some(1.0));
        assert_eq!(finite_gain(f32::MIN), Some(0.0));
        for level in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX] {
            assert_eq!(finite_gain(level), None, "{level}");
        }
    }

    #[test]
    fn db_to_multiplier_negative_6db() {
        approx_eq(db_to_multiplier(-6.0), 0.5, 0.02);
    }

    #[test]
    fn db_to_multiplier_positive_6db() {
        approx_eq(db_to_multiplier(6.0), 2.0, 0.05);
    }
}
