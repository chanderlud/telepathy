use super::{SeaDequantTab, SeaQuantTab, SeaResidualSize, sea_div};

#[test]
fn live_streams_share_their_dequantization_table() {
    let first = SeaDequantTab::init(4);
    let second = SeaDequantTab::init(4);
    assert!(std::sync::Arc::ptr_eq(&first, &second));
    assert_ne!(
        first.get_dqt(5).0.len(),
        SeaDequantTab::init(3).get_dqt(5).0.len()
    );
}

fn all_residual_sizes() -> [SeaResidualSize; 8] {
    [
        SeaResidualSize::One,
        SeaResidualSize::Two,
        SeaResidualSize::Three,
        SeaResidualSize::Four,
        SeaResidualSize::Five,
        SeaResidualSize::Six,
        SeaResidualSize::Seven,
        SeaResidualSize::Eight,
    ]
}

#[test]
fn quantize_then_dequantize_round_trip_for_all_residual_sizes() {
    let quant = SeaQuantTab::init();
    let dequant = SeaDequantTab::init(4);

    for residual_size in all_residual_sizes() {
        let bits = residual_size as usize;
        let clamp_limit = residual_size.to_binary_combinations() as i32;
        let quant_offset = quant.offsets[bits] as i32 + clamp_limit;

        let reciprocal = dequant.get_scalefactor_reciprocals(bits)[0] as i64;
        let (dqt, stride) = dequant.get_dqt(bits);
        let dqt_row = &dqt[..stride];

        for expected in dqt_row {
            let scaled = sea_div(*expected, reciprocal);
            let clamped = scaled.clamp(-clamp_limit, clamp_limit);
            let quantized = quant.quant_tab[(quant_offset + clamped) as usize] as usize;
            let reconstructed = dqt_row[quantized];

            assert_eq!(
                reconstructed, *expected,
                "round-trip mismatch for residual_size={bits}, expected={expected}, quantized={quantized}"
            );
        }
    }
}

#[test]
fn quantize_then_dequantize_round_trip_over_scalefactors() {
    let quant = SeaQuantTab::init();
    let dequant = SeaDequantTab::init(4);
    let scale_factor_indices = [0usize, 5, 15];

    for residual_size in all_residual_sizes() {
        let bits = residual_size as usize;
        let clamp_limit = residual_size.to_binary_combinations() as i32;
        let quant_offset = quant.offsets[bits] as i32 + clamp_limit;

        for scale_factor in scale_factor_indices {
            let reciprocal = dequant.get_scalefactor_reciprocals(bits)[scale_factor] as i64;
            let (dqt, stride) = dequant.get_dqt(bits);
            let dqt_row = &dqt[scale_factor * stride..(scale_factor + 1) * stride];

            for expected in dqt_row {
                let scaled = sea_div(*expected, reciprocal);
                let clamped = scaled.clamp(-clamp_limit, clamp_limit);
                let quantized = quant.quant_tab[(quant_offset + clamped) as usize] as usize;
                let reconstructed = dqt_row[quantized];

                assert_eq!(
                    reconstructed, *expected,
                    "round-trip mismatch: bits={bits}, sf={scale_factor}, expected={expected}, quantized={quantized}"
                );
            }
        }
    }
}

#[test]
fn residual_size_try_from_u8_boundaries() {
    assert_eq!(SeaResidualSize::try_from_u8(0), None);
    assert_eq!(SeaResidualSize::try_from_u8(1), Some(SeaResidualSize::One));
    assert_eq!(
        SeaResidualSize::try_from_u8(8),
        Some(SeaResidualSize::Eight)
    );
    assert_eq!(SeaResidualSize::try_from_u8(9), None);
}
