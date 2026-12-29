//! Audio device enumeration and selection.

mod cpal_host;
mod direction;
mod error;
mod mock_host;
#[cfg(all(test, not(target_family = "wasm")))]
pub(crate) mod scripted_device;

#[cfg(not(target_family = "wasm"))]
use crate::internal::traits::AudioInput;
use crate::internal::traits::AudioOutput;
use crate::io::StreamErrorCallback;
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
    type InputStream: Send + Sync + 'static;
    type OutputStream: Send + Sync + 'static;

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
    pub name: String,
    pub id: String,
}

/// Collection of available input and output audio devices.
#[derive(Debug, Clone)]
pub struct AudioDeviceList {
    pub input_devices: Vec<AudioDeviceInfo>,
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
