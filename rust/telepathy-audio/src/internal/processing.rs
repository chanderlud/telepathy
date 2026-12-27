//! Sample conversions for one frame.
//!
//! Every target runs the same scalar code, so a sample converts to the same
//! value everywhere. A 480-sample frame costs well under a microsecond, against
//! tens of microseconds for noise suppression and encoding.
//!
//! No conversion produces NaN. A NaN sample or factor becomes silence, and
//! infinities and values out of range become the nearest value in range. Only
//! [`calculate_rms`] passes a NaN on.
//!
//! Conversions between two slices stop at the end of the shorter one.

/// Multiplies samples by a volume and limits them to [-1.0, 1.0].
///
/// # Example
///
/// ```rust
/// use telepathy_audio::internal::processing::multiply;
///
/// let mut samples = [0.5f32; 480];
/// multiply(&mut samples, 0.8); // Apply 80% volume
/// assert!(samples.iter().all(|&s| s == 0.4));
/// ```
pub fn multiply(frame: &mut [f32], factor: f32) {
    for sample in frame {
        *sample = unit_range(*sample * factor);
    }
}

/// Converts i16 samples to f32, scales them and limits them to [-1.0, 1.0].
pub fn i16_to_f32(ints: &[i16], out: &mut [f32], scale: f32) {
    for (out, &sample) in out.iter_mut().zip(ints) {
        *out = unit_range(sample as f32 * scale);
    }
}

/// Scales samples and truncates them to whole numbers in the i16 range, which
/// is what the denoiser and the encoder work with. Zero is always positive.
pub fn scale_to_i16_range(floats: &mut [f32], scale: f32) {
    for sample in floats {
        // The cast truncates, saturates and turns NaN into zero. Unlike
        // `f32::trunc` it needs no library call on x86-64.
        let truncated = (*sample * scale) as i32 as f32;
        *sample = truncated.clamp(i16::MIN as f32, i16::MAX as f32);
    }
}

/// Converts f32 samples in the i16 range to i16. The result is that of
/// `as i16`, but going through i32 lets compilers vectorize the loop.
pub fn f32_to_i16(floats: &[f32], output: &mut [i16]) {
    for (out, &sample) in output.iter_mut().zip(floats) {
        *out = (sample as i32).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    }
}

/// Calculates the RMS (Root Mean Square) of the frame, which is zero for an
/// empty one.
pub fn calculate_rms(data: &[f32]) -> f32 {
    if data.is_empty() {
        return 0.0;
    }
    // Four sums, because the compiler may not reorder a single one.
    let (blocks, remainder) = data.as_chunks::<4>();
    let mut sums = [0_f32; 4];
    for block in blocks {
        for (sum, sample) in sums.iter_mut().zip(block) {
            *sum += sample * sample;
        }
    }
    for (sum, sample) in sums.iter_mut().zip(remainder) {
        *sum += sample * sample;
    }
    (sums.iter().sum::<f32>() / data.len() as f32).sqrt()
}

fn unit_range(sample: f32) -> f32 {
    if sample.is_nan() {
        0.0
    } else {
        sample.clamp(-1.0, 1.0)
    }
}
