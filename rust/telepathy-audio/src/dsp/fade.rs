#[inline]
pub(crate) fn hann_fade_in(i: usize, len: usize) -> f32 {
    // t in (0, 1]
    let t = (i + 1) as f32 / len as f32;
    0.5 - 0.5 * (std::f32::consts::PI * t).cos()
}

#[inline]
pub(crate) fn hann_fade_out(i: usize, len: usize) -> f32 {
    // t in (0, 1]
    let t = (i + 1) as f32 / len as f32;
    0.5 + 0.5 * (std::f32::consts::PI * t).cos()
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
    fn hann_fade_in_starts_near_zero() {
        let len = 64;
        let expected = 0.5 - 0.5 * (std::f32::consts::PI / len as f32).cos();
        approx_eq(hann_fade_in(0, len), expected, f32::EPSILON * 4.0);
    }

    #[test]
    fn hann_fade_in_ends_at_one() {
        let len = 64;
        approx_eq(hann_fade_in(len - 1, len), 1.0, f32::EPSILON * 4.0);
    }

    #[test]
    fn hann_fade_out_starts_near_one() {
        let len = 64;
        approx_eq(hann_fade_out(0, len), 1.0, 0.001);
    }

    #[test]
    fn hann_fade_out_ends_near_zero() {
        let len = 64;
        approx_eq(hann_fade_out(len - 1, len), 0.0, f32::EPSILON * 4.0);
    }

    #[test]
    fn hann_fade_in_is_monotonically_increasing() {
        let len = 64;
        for i in 0..(len - 1) {
            assert!(hann_fade_in(i + 1, len) >= hann_fade_in(i, len));
        }
    }

    #[test]
    fn hann_fade_out_is_monotonically_decreasing() {
        let len = 64;
        for i in 0..(len - 1) {
            assert!(hann_fade_out(i + 1, len) <= hann_fade_out(i, len));
        }
    }

    #[test]
    fn hann_fade_in_plus_fade_out_equals_one() {
        let len = 64;
        for i in 0..len {
            approx_eq(
                hann_fade_in(i, len) + hann_fade_out(i, len),
                1.0,
                f32::EPSILON * 4.0,
            );
        }
    }
}
