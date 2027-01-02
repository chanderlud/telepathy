//! The arithmetic on samples: gain, fades, resampling and conversion between formats.

mod fade;
mod gain;
mod resampler;
mod samples;

pub(crate) use fade::{hann_fade_in, hann_fade_out};
pub use gain::{db_to_multiplier, finite_gain};
pub use resampler::resampler_factory;
pub(crate) use samples::to_i16;
pub use samples::{calculate_rms, f32_to_i16, i16_to_f32, multiply, scale_to_i16_range};
