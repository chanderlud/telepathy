//! Vendored and modified copy of the SEA codec (Simple Embedded Audio Codec) by
//! Dani Biró, <https://github.com/Daninet/sea-codec>, used under the MIT License.
//! Copyright © 2025 Dani Biró.
//!
//! This copy works on single frames of 480 samples, and its file header has no
//! metadata or `total_frames`. The chunk format is upstream's.
//!
//! Setting `EncoderSettings::vbr_residual_beam_width` enables the VBR effort levels
//! of upstream v0.8.0, with these deliberate deviations:
//!
//! - Periods are analysed at the base residual width, where upstream uses base + 1.
//!   It is cheaper and measured 0.1 to 0.9 dB better SNR here.
//! - Periods longer than 20 frames use the scalar pass, where upstream panics.
//!   Shorter periods work, where upstream reads past its buffer.
//! - Only the beam path has overflow guards, to keep the fast and CBR loops fast.

pub mod codec;
pub mod decoder;
pub mod encoder;
