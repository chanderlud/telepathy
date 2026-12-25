//! The sample conversions as callers use them, with input and output slices of
//! different lengths.

use telepathy_audio::internal::processing::wide_i16_to_f32;

const SCALE: f32 = 1.0 / i16::MAX as f32;

#[test]
fn wide_i16_to_f32_stays_inside_the_shorter_slice() {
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

        wide_i16_to_f32(&ints, &mut buffer[..output_len], SCALE);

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
