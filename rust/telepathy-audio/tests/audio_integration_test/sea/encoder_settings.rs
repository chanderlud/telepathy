use super::SAMPLE_RATE;
use telepathy_audio::sea::codec::SeaError;
use telepathy_audio::sea::encoder::{EncoderSettings, SeaEncoder};

#[test]
fn invalid_encoder_settings_are_rejected() {
    let invalid_scale_factor_bits = EncoderSettings {
        scale_factor_bits: 0,
        ..EncoderSettings::default()
    };
    let invalid_scale_factor_frames = EncoderSettings {
        scale_factor_frames: 0,
        ..EncoderSettings::default()
    };
    let invalid_chunk_divisibility = EncoderSettings {
        frames_per_chunk: 480,
        scale_factor_frames: 21,
        ..EncoderSettings::default()
    };
    let invalid_geometry = EncoderSettings {
        frames_per_chunk: 240,
        ..EncoderSettings::default()
    };
    let invalid_residual_bits_below_range = EncoderSettings {
        residual_bits: 0.9,
        ..EncoderSettings::default()
    };
    let invalid_residual_bits_above_range = EncoderSettings {
        residual_bits: 9.0,
        ..EncoderSettings::default()
    };
    let invalid_residual_bits_nan = EncoderSettings {
        residual_bits: f32::NAN,
        ..EncoderSettings::default()
    };
    let invalid_residual_bits_infinity = EncoderSettings {
        residual_bits: f32::INFINITY,
        ..EncoderSettings::default()
    };
    let invalid_residual_bits_negative_infinity = EncoderSettings {
        residual_bits: f32::NEG_INFINITY,
        ..EncoderSettings::default()
    };
    let invalid_scale_factor_bits_above_range = EncoderSettings {
        scale_factor_bits: 9,
        ..EncoderSettings::default()
    };

    let res_bits = SeaEncoder::new(1, SAMPLE_RATE, invalid_scale_factor_bits);
    let res_frames = SeaEncoder::new(1, SAMPLE_RATE, invalid_scale_factor_frames);
    let res_divisibility = SeaEncoder::new(1, SAMPLE_RATE, invalid_chunk_divisibility);
    let res_geometry = SeaEncoder::new(1, SAMPLE_RATE, invalid_geometry);
    let res_residual_below = SeaEncoder::new(1, SAMPLE_RATE, invalid_residual_bits_below_range);
    let res_residual_above = SeaEncoder::new(1, SAMPLE_RATE, invalid_residual_bits_above_range);
    let res_residual_nan = SeaEncoder::new(1, SAMPLE_RATE, invalid_residual_bits_nan);
    let res_residual_infinity = SeaEncoder::new(1, SAMPLE_RATE, invalid_residual_bits_infinity);
    let res_residual_negative_infinity =
        SeaEncoder::new(1, SAMPLE_RATE, invalid_residual_bits_negative_infinity);
    let res_scale_factor_above =
        SeaEncoder::new(1, SAMPLE_RATE, invalid_scale_factor_bits_above_range);
    let res_sample_rate_zero = SeaEncoder::new(1, 0, EncoderSettings::default());
    let res_channels_zero = SeaEncoder::new(0, SAMPLE_RATE, EncoderSettings::default());

    assert!(matches!(res_bits, Err(SeaError::InvalidParameters)));
    assert!(matches!(res_frames, Err(SeaError::InvalidParameters)));
    assert!(matches!(res_divisibility, Err(SeaError::InvalidParameters)));
    assert!(matches!(res_geometry, Err(SeaError::InvalidParameters)));
    assert!(matches!(
        res_residual_below,
        Err(SeaError::InvalidParameters)
    ));
    assert!(matches!(
        res_residual_above,
        Err(SeaError::InvalidParameters)
    ));
    assert!(matches!(res_residual_nan, Err(SeaError::InvalidParameters)));
    assert!(matches!(
        res_residual_infinity,
        Err(SeaError::InvalidParameters)
    ));
    assert!(matches!(
        res_residual_negative_infinity,
        Err(SeaError::InvalidParameters)
    ));
    assert!(matches!(
        res_scale_factor_above,
        Err(SeaError::InvalidParameters)
    ));
    assert!(matches!(
        res_sample_rate_zero,
        Err(SeaError::InvalidParameters)
    ));
    assert!(matches!(
        res_channels_zero,
        Err(SeaError::InvalidParameters)
    ));
}

#[test]
fn new_rejects_zero_channels() {
    let result = SeaEncoder::new(0, 48_000, EncoderSettings::default());
    assert!(matches!(result, Err(SeaError::InvalidParameters)));
}

#[test]
fn new_rejects_zero_sample_rate() {
    let result = SeaEncoder::new(1, 0, EncoderSettings::default());
    assert!(matches!(result, Err(SeaError::InvalidParameters)));
}
