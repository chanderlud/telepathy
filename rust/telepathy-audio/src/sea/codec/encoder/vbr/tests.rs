use super::VbrEncoder;
use crate::sea::codec::encoder::{ActiveEncoder, SeaEncoderTrait};
use crate::sea::codec::file::{SeaFile, SeaFileHeader};
use crate::sea::encoder::EncoderSettings;

fn header() -> SeaFileHeader {
    SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: 0,
        frames_per_chunk: 480,
        sample_rate: 48_000,
    }
}

fn synthetic_frame() -> [i16; 480] {
    let mut frame = [0i16; 480];
    for (i, sample) in frame.iter_mut().enumerate() {
        let a = ((i as i32 * 73) % 2200) - 1100;
        let b = ((i as i32 * 19) % 500) - 250;
        *sample = (a * 10 + b * 8) as i16;
    }
    frame
}

fn vbr_settings(beam_width: u8) -> EncoderSettings {
    EncoderSettings {
        vbr: true,
        vbr_residual_beam_width: beam_width,
        ..EncoderSettings::default()
    }
}

#[test]
fn vbr_encoder_emits_residual_size_stream() {
    let settings = vbr_settings(0);
    let mut encoder = VbrEncoder::new(&header(), &settings);
    let input = synthetic_frame();

    let mut scale_factors = Vec::new();
    let mut residuals = Vec::new();
    let mut residual_bits = Vec::new();
    encoder.encode_into(
        &input,
        &mut scale_factors,
        &mut residuals,
        &mut residual_bits,
    );

    assert_eq!(residuals.len(), input.len());
    assert_eq!(
        scale_factors.len(),
        (input.len() / header().channels as usize).div_ceil(settings.scale_factor_frames as usize)
            * header().channels as usize
    );
    assert_eq!(residual_bits.len(), scale_factors.len());
}

/// Chunks carry the weights as `i16`, so a weight outside that range would
/// desynchronise the decoder.
#[test]
fn lms_weights_stay_within_i16_on_worst_case_signals() {
    fn square(n: usize) -> Vec<i16> {
        (0..n)
            .map(|i| if (i / 24) % 2 == 0 { 32_000 } else { -32_000 })
            .collect()
    }
    fn sweep(n: usize) -> Vec<i16> {
        let mut phase = 0.0f64;
        let seconds = n as f64 / 48_000.0;
        (0..n)
            .map(|i| {
                let t = i as f64 / 48_000.0;
                // 100 Hz -> 4 kHz across the whole probe.
                let f = 100.0 * (40f64.powf(t / seconds));
                phase += 2.0 * std::f64::consts::PI * f / 48_000.0;
                (phase.sin() * 32_000.0) as i16
            })
            .collect()
    }
    let signals: [(&str, Vec<i16>); 2] = [
        ("square32000", square(480 * 50)),
        ("loud_sweep", sweep(480 * 50)),
    ];
    for (name, signal) in signals {
        let (frames, _) = signal.as_chunks::<480>();
        for residual_bits in [2.0f32, 8.0] {
            for vbr_residual_beam_width in [0u8, 6] {
                let settings = EncoderSettings {
                    vbr: true,
                    residual_bits,
                    vbr_residual_beam_width,
                    ..EncoderSettings::default()
                };
                let mut encoder_file = SeaFile::new(header(), &settings).unwrap();
                let (mut min_weight, mut max_weight) = (i32::MAX, i32::MIN);
                for frame in frames {
                    let mut encoded = Vec::new();
                    encoder_file.make_chunk(frame, &mut encoded).unwrap();
                    let ActiveEncoder::Vbr(vbr) = encoder_file.encoder.as_ref().unwrap() else {
                        panic!("expected VBR encoder");
                    };
                    for weight in vbr.base_encoder.lms.iter().flat_map(|lms| lms.weights) {
                        min_weight = min_weight.min(weight);
                        max_weight = max_weight.max(weight);
                    }
                }
                assert!(
                    min_weight >= i16::MIN as i32 && max_weight <= i16::MAX as i32,
                    "{name} bits={residual_bits} beam={vbr_residual_beam_width}: weights [{min_weight}, {max_weight}] leave i16"
                );
            }
        }
    }
}

/// The rate left for samples after the side data of a chunk, less the share of
/// periods that get one bit more.
#[test]
fn the_target_rate_pays_for_the_side_data() {
    let target = |residual_bits: f32, vbr_residual_beam_width: u8| {
        let settings = EncoderSettings {
            vbr: true,
            residual_bits,
            vbr_residual_beam_width,
            ..EncoderSettings::default()
        };
        VbrEncoder::new(&header(), &settings).vbr_target_bitrate
    };
    // Per sample: 128 bits of predictor state in 480, and 4 + 2 bits in 20.
    let side_data = 128.0 / 480.0 + 6.0 / 20.0;
    for (residual_bits, effort, correction) in [
        (5.0, 0, 0.05),
        (5.0, 2, 0.10 + 0.0016),
        (7.5, 2, 0.15 + 0.0008),
        (8.0, 2, 0.10 + 0.0016),
    ] {
        let expected = residual_bits - side_data - correction;
        let actual = target(residual_bits, effort);
        assert!(
            (actual - expected).abs() < 1e-5,
            "{residual_bits} bits, effort {effort}: {actual}, not {expected}"
        );
    }
}
