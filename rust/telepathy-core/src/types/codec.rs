use telepathy_audio::sea::encoder::MAX_VBR_EFFORT;

/// How this side encodes its audio in direct calls and audio tests. Plain data that
/// crosses to the frontend whole. The core limits it when it takes it over.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CodecConfig {
    pub enabled: bool,

    pub vbr: bool,

    /// the compression level
    pub residual_bits: f32,

    /// local VBR encoder effort (0 = fast encoder). Encoder-only, so it is
    /// not negotiated with the peer and applies whenever this side encodes VBR.
    pub vbr_effort: u8,
}

impl CodecConfig {
    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(ignore))]
    pub fn new(enabled: bool, vbr: bool, residual_bits: f32) -> Self {
        Self {
            enabled,
            vbr,
            residual_bits,
            vbr_effort: 0,
        }
    }

    /// Clamps the effort, and the bits to what peers accept in an audio header.
    pub(crate) fn within_limits(self) -> Self {
        Self {
            // NaN passes through `clamp`, and `max` replaces it.
            residual_bits: self.residual_bits.clamp(2.0, 8.0).max(2.0),
            vbr_effort: self.vbr_effort.min(MAX_VBR_EFFORT),
            ..self
        }
    }
}
