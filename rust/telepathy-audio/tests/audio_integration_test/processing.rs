//! The sample conversions as callers use them, with input and output slices of
//! different lengths.

use telepathy_audio::internal::processing::{
    calculate_rms, f32_to_i16, i16_to_f32, multiply, scale_to_i16_range,
};

const SCALE: f32 = 1.0 / i16::MAX as f32;

#[test]
fn i16_to_f32_stays_inside_the_shorter_slice() {
    let converted = SCALE;
    let mut failures = Vec::new();

    for (input_len, output_len) in [
        (16, 0),
        (16, 1),
        (16, 8),
        (16, 15),
        (32, 16),
        (32, 17),
        (480, 240),
        (32, 48),
    ] {
        let ints = vec![1_i16; input_len];
        // The output is the front of a larger buffer, so an overrun lands in
        // memory this test owns.
        let mut buffer = vec![0_f32; input_len.max(output_len)];

        i16_to_f32(&ints, &mut buffer[..output_len], SCALE);

        let (written, untouched) = buffer.split_at(input_len.min(output_len));
        if written.iter().any(|&sample| sample != converted)
            || untouched.iter().any(|&sample| sample != 0.0)
        {
            failures.push((input_len, output_len));
        }
    }

    assert!(
        failures.is_empty(),
        "wrong range written for (input, output) lengths {failures:?}"
    );
}

/// Repeats each case across a whole frame and one sample more, so a vectorized
/// loop and the samples left over must agree.
fn repeated<T: Copy>(cases: &[T]) -> Vec<T> {
    cases.iter().copied().cycle().take(481).collect()
}

/// Compares bit patterns, which tells -0.0 from 0.0 and finds a stray NaN.
fn assert_same_bits(converted: &[f32], expected: &[f32]) {
    for (index, (converted, expected)) in converted.iter().zip(expected).enumerate() {
        assert_eq!(
            converted.to_bits(),
            expected.to_bits(),
            "sample {index} is {converted:?}, expected {expected:?}"
        );
    }
}

#[test]
fn scaling_to_the_i16_range_defines_every_result() {
    let cases = [
        (0.5, 16_383.0),
        (-0.5, -16_383.0),
        (1.0, 32_767.0),
        (-1.0, -32_767.0),
        (1.5, 32_767.0),
        (-1.5, -32_768.0),
        (1e30, 32_767.0),
        (-1e30, -32_768.0),
        (f32::INFINITY, 32_767.0),
        (f32::NEG_INFINITY, -32_768.0),
        (f32::NAN, 0.0),
        (0.0, 0.0),
        (-0.0, 0.0),
        (1e-6, 0.0),
        (-1e-6, 0.0),
    ];
    let mut samples = repeated(&cases.map(|(sample, _)| sample));
    scale_to_i16_range(&mut samples, i16::MAX as f32);
    assert_same_bits(&samples, &repeated(&cases.map(|(_, expected)| expected)));
}

#[test]
fn narrowing_to_i16_defines_every_result() {
    let cases = [
        (100.9, 100),
        (-100.9, -100),
        (32_767.9, 32_767),
        (32_768.0, 32_767),
        (-32_768.9, -32_768),
        (-32_769.0, -32_768),
        (2_147_483_648.0, 32_767),
        (-2_147_483_904.0, -32_768),
        (f32::MAX, 32_767),
        (f32::INFINITY, 32_767),
        (f32::NEG_INFINITY, -32_768),
        (f32::NAN, 0),
        (-0.0, 0),
    ];
    let samples = repeated(&cases.map(|(sample, _)| sample));
    let mut converted = vec![0; samples.len()];
    f32_to_i16(&samples, &mut converted);
    assert_eq!(converted, repeated(&cases.map(|(_, expected)| expected)));
}

#[test]
fn widening_from_i16_defines_every_result() {
    let samples = [0, 1, -1, i16::MAX, i16::MIN];
    for (scale, expected) in [
        (0.5, [0.0, 0.5, -0.5, 1.0, -1.0]),
        (SCALE, [0.0, SCALE, -SCALE, 1.0, -1.0]),
        (f32::INFINITY, [0.0, 1.0, -1.0, 1.0, -1.0]),
        (f32::NAN, [0.0; 5]),
    ] {
        let samples = repeated(&samples);
        let mut converted = vec![0.0; samples.len()];
        i16_to_f32(&samples, &mut converted, scale);
        assert_same_bits(&converted, &repeated(&expected));
    }
}

#[test]
fn multiplying_defines_every_result() {
    let samples = [0.5, -0.5, -0.0, f32::INFINITY, f32::NEG_INFINITY, f32::NAN];
    for (factor, expected) in [
        (0.5, [0.25, -0.25, -0.0, 1.0, -1.0, 0.0]),
        (4.0, [1.0, -1.0, -0.0, 1.0, -1.0, 0.0]),
        (0.0, [0.0, -0.0, -0.0, 0.0, 0.0, 0.0]),
        (f32::INFINITY, [1.0, -1.0, 0.0, 1.0, -1.0, 0.0]),
        (f32::NAN, [0.0; 6]),
    ] {
        let mut frame = repeated(&samples);
        multiply(&mut frame, factor);
        assert_same_bits(&frame, &repeated(&expected));
    }
}

#[test]
fn rms_defines_every_result() {
    assert_eq!(calculate_rms(&[]), 0.0);
    assert_eq!(calculate_rms(&[-0.0; 481]).to_bits(), 0.0_f32.to_bits());
    assert_eq!(calculate_rms(&[-32_768.0; 481]), 32_768.0);
    assert_eq!(calculate_rms(&[f32::NEG_INFINITY; 481]), f32::INFINITY);
    let mut one_nan = [0.5; 481];
    one_nan[480] = f32::NAN;
    assert!(calculate_rms(&one_nan).is_nan());
}
