pub const LMS_LEN: usize = 4;
const FLOATING_BITS: usize = 3;

#[derive(Debug, Clone)]
pub struct SeaLMS {
    pub history: [i32; LMS_LEN],
    pub weights: [i32; LMS_LEN],
}

impl SeaLMS {
    pub fn new() -> Self {
        Self {
            history: [0; LMS_LEN],
            weights: [0; LMS_LEN],
        }
    }

    pub fn init_vec(channels: u32) -> Vec<SeaLMS> {
        let mut lms_vec = Vec::with_capacity(channels as usize);
        for _ in 0..channels {
            let mut lms = SeaLMS {
                history: [0; LMS_LEN],
                weights: [0; LMS_LEN],
            };
            lms.weights[LMS_LEN - 2] = -(1 << (16 - FLOATING_BITS));
            lms.weights[LMS_LEN - 1] = 1 << (17 - FLOATING_BITS);

            lms_vec.push(lms);
        }
        lms_vec
    }

    /// A received frame supplies the history and weights, so the arithmetic here
    /// and in `update` wraps instead of panicking on extreme values.
    pub fn predict(&self) -> i32 {
        let mut prediction: i32 = 0;

        for i in 0..LMS_LEN {
            prediction = prediction.wrapping_add(self.weights[i].wrapping_mul(self.history[i]));
        }

        prediction >> (16 - FLOATING_BITS)
    }

    pub fn update(&mut self, sample: i16, residual: i32) {
        let delta = residual >> (FLOATING_BITS + 1);
        for i in 0..LMS_LEN {
            let sign = (self.history[i] >> 31) | 1;
            self.weights[i] = self.weights[i].wrapping_add(delta * sign);
        }

        self.history.copy_within(1.., 0);
        self.history[LMS_LEN - 1] = sample as i32;
    }

    /// Limits the weights to the `i16` range a chunk header can carry. An encoder
    /// must do this before every chunk, or the decoder starts from other weights.
    pub fn limit_weights(&mut self) {
        for weight in &mut self.weights {
            *weight = (*weight).clamp(i16::MIN as i32, i16::MAX as i32);
        }
    }

    pub fn get_weights_penalty(&self) -> u64 {
        let mut sum: i64 = 0;

        for &weight in &self.weights {
            sum += weight as i64 * weight as i64;
        }

        let penalty = (sum >> 18) - 0x8ff;
        (penalty.max(0) as u64).pow(2)
    }

    pub fn serialize(&self) -> [u8; LMS_LEN * 4] {
        let mut output = [0u8; LMS_LEN * 4];

        for i in 0..LMS_LEN {
            let history_bytes = self.history[i].to_le_bytes();
            output[i * 2] = history_bytes[0];
            output[i * 2 + 1] = history_bytes[1];

            let weights_bytes = self.weights[i].to_le_bytes();
            output[LMS_LEN * 2 + i * 2] = weights_bytes[0];
            output[LMS_LEN * 2 + i * 2 + 1] = weights_bytes[1];
        }

        output
    }

    pub fn from_bytes(data: &[u8; LMS_LEN * 4]) -> Self {
        let mut history = [0i32; LMS_LEN];
        let mut weights = [0i32; LMS_LEN];

        for i in 0..LMS_LEN {
            let i16_history = i16::from_le_bytes([data[i * 2], data[i * 2 + 1]]);
            history[i] = i16_history as i32;

            let i16_weights =
                i16::from_le_bytes([data[LMS_LEN * 2 + i * 2], data[LMS_LEN * 2 + i * 2 + 1]]);
            weights[i] = i16_weights as i32;
        }

        SeaLMS { history, weights }
    }
}

#[inline(always)]
pub fn clamp_i16(v: i32) -> i16 {
    v.clamp(i16::MIN as i32, i16::MAX as i32) as i16
}

#[cfg(test)]
mod tests {
    use super::SeaLMS;

    #[test]
    fn predict_update_round_trip_tracks_signal() {
        let mut lms = SeaLMS::init_vec(1).pop().unwrap();
        let samples = [1200i16, -300, 900, -1100, 700, -50, 400, -800];

        for sample in samples {
            let predicted = lms.predict();
            let residual = sample as i32 - predicted;
            let reconstructed = predicted + residual;
            assert_eq!(reconstructed, sample as i32);

            lms.update(sample, residual);
            assert_eq!(lms.history[super::LMS_LEN - 1], sample as i32);
        }
    }

    #[test]
    fn weights_converge_for_stationary_signal() {
        let mut lms = SeaLMS::init_vec(1).pop().unwrap();
        let target = 1500i16;
        let mut abs_residuals = Vec::with_capacity(256);

        for _ in 0..256 {
            let predicted = lms.predict();
            let residual = target as i32 - predicted;
            abs_residuals.push(residual.unsigned_abs() as u64);
            lms.update(target, residual);
        }

        let head_avg: u64 = abs_residuals[..32].iter().sum::<u64>() / 32;
        let tail_avg: u64 = abs_residuals[224..].iter().sum::<u64>() / 32;

        assert!(
            tail_avg < head_avg,
            "expected convergence, head_avg={head_avg}, tail_avg={tail_avg}"
        );
    }

    #[test]
    fn only_large_weights_are_penalized() {
        for (weights, penalty) in [
            ([0, 0, -8_192, 16_384], 0),
            ([24_570, 0, 0, 0], 0),
            ([24_580, 0, 0, 0], 1),
            ([32_767, -32_767, 32_767, -32_767], 14_080 * 14_080),
        ] {
            let lms = SeaLMS {
                history: [0; 4],
                weights,
            };
            assert_eq!(lms.get_weights_penalty(), penalty, "{weights:?}");
        }
    }
}
