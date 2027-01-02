//! Audio devices, and the hosts that list and open them.
//!
//! [`CpalAudioHost`] uses the devices of the system. [`MockAudioHost`] stands in for
//! it in tests on machines without audio hardware.

mod cpal_host;
mod direction;
mod error;
mod mock_host;
mod streams;

use crate::io::StreamErrorCallback;
pub use crate::processor::{AudioInput, AudioOutput};
use cpal::Device;
use cpal::traits::DeviceTrait;
pub use cpal_host::CpalAudioHost;
pub use direction::DeviceDirection;
pub use error::DeviceError;
pub use mock_host::{MockAudioHost, MockAudioInput, MockAudioOutput};
#[cfg(target_os = "ios")]
use std::sync::{Mutex, MutexGuard, PoisonError};

#[cfg(target_os = "ios")]
static SESSION_CHANGE: Mutex<()> = Mutex::new(());

/// Enumerates audio devices and opens streams on them. Dropping a returned stream
/// stops its audio.
pub trait AudioHost {
    /// Keeps an input stream open.
    type InputStream: Send + Sync + 'static;
    /// Keeps an output stream open.
    type OutputStream: Send + Sync + 'static;

    /// Lists the devices that are connected now.
    fn list_all_devices(&self) -> Result<AudioDeviceList, DeviceError>;

    /// `None` selects the default input device.
    fn input_sample_rate(&self, device_id: Option<&str>) -> Result<u32, DeviceError>;

    /// Returns the source of the samples, the device's sample rate and the
    /// stream. `error_callback` replaces the default error log.
    #[cfg(not(target_family = "wasm"))]
    fn open_input(
        &self,
        device_id: Option<&str>,
        error_callback: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioInput + Send + 'static, u32, Self::InputStream), DeviceError>;

    /// Returns the destination of the samples, the device's sample rate and the
    /// stream. `error_callback` replaces the default error log.
    fn open_output(
        &self,
        device_id: Option<&str>,
        error_callback: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioOutput + Send + 'static, u32, Self::OutputStream), DeviceError>;
}

/// An audio device and the ID that selects it.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioDeviceInfo {
    /// The name to show to users. Two devices can have the same one.
    pub name: String,
    /// Selects the device in [`AudioInputBuilder::device`](crate::io::AudioInputBuilder::device)
    /// and [`AudioOutputBuilder::device`](crate::io::AudioOutputBuilder::device).
    pub id: String,
}

/// The devices of a host.
#[derive(Debug, Clone)]
pub struct AudioDeviceList {
    /// Microphones and other capture devices.
    pub input_devices: Vec<AudioDeviceInfo>,
    /// Speakers and other playback devices.
    pub output_devices: Vec<AudioDeviceInfo>,
}

/// Returns `None` if the device's name or ID cannot be read.
fn device_to_info(device: &Device) -> Option<AudioDeviceInfo> {
    let description = device.description().ok()?;
    let name = description
        .extended()
        .next()
        .map(|s| s.to_string())
        .unwrap_or(description.name().to_string());
    let id = device.id().ok()?.to_string();
    Some(AudioDeviceInfo { name, id })
}

/// Hold this while the audio session changes and while a sound's stream starts. A change can
/// replace the output device, and a stream that is starting on the old one then hangs until
/// iOS aborts the app (MS-AUDIO-21).
#[cfg(target_os = "ios")]
pub fn lock_session_change() -> MutexGuard<'static, ()> {
    SESSION_CHANGE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}
