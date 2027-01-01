//! Chooses the scale factors and the residuals of a chunk.

mod cbr;
mod overflow_guards;
mod scale_factor_search;
mod vbr;

pub use cbr::CbrEncoder;
pub use vbr::VbrEncoder;

pub trait SeaEncoderTrait {
    fn encode_into(
        &mut self,
        input_slice: &[i16],
        scale_factors: &mut Vec<u8>,
        residuals: &mut Vec<u8>,
        residual_bits: &mut Vec<u8>,
    );
}

#[expect(
    clippy::large_enum_variant,
    reason = "keeping encoders inline avoids heap allocation and per-chunk pointer indirection"
)]
pub(crate) enum ActiveEncoder {
    Cbr(CbrEncoder),
    Vbr(VbrEncoder),
}
