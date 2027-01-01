mod capabilities;
mod capture_device;
mod codecs;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod desktop_ffmpeg;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod media_pipes;
#[cfg(any(
    test,
    not(any(target_os = "windows", target_os = "macos", target_os = "linux"))
))]
mod unsupported;

use crate::engine::error::Error;
pub(crate) use capabilities::{CapabilityCache, CapabilityProbe};
pub(crate) use capture_device::Device;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) use codecs::encoder_from_str;
pub(crate) use codecs::{Decoder, Encoder};
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use desktop_ffmpeg as selected;
pub(crate) use selected::{prepare_sender, run_receiver, run_sender};
#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
use unsupported as selected;

type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlaybackConfig {
    decoder: Decoder,
    width: u32,
    height: u32,
}

impl PlaybackConfig {
    pub(crate) const fn new(decoder: Decoder, width: u32, height: u32) -> Self {
        Self {
            decoder,
            width,
            height,
        }
    }
}

#[cfg(test)]
mod tests;
