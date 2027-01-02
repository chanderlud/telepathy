#[cfg(not(target_family = "wasm"))]
use super::streams::open_input_stream;
use super::streams::open_output_stream;
use crate::devices::{AudioDeviceList, AudioHost, DeviceDirection, DeviceError, device_to_info};
use crate::io::StreamErrorCallback;
#[cfg(not(target_family = "wasm"))]
use crate::processor::{AudioInput, RingBufferInput, RingBufferSender};
use crate::processor::{AudioOutput, RingBufferOutput, ring_frames};
use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{Device, DeviceId, Stream};
use rtrb::RingBuffer;
use std::fmt;
use std::sync::Arc;
#[cfg(not(target_family = "wasm"))]
use std::sync::Condvar;

/// The platform's default audio backend.
#[derive(Clone)]
pub struct CpalAudioHost {
    host: Arc<cpal::Host>,
}

impl CpalAudioHost {
    /// Uses cpal's default host. Convert from an `Arc<cpal::Host>` to use another.
    pub fn new() -> Self {
        let host = cpal::default_host();
        Self {
            host: Arc::new(host),
        }
    }

    pub(crate) fn inner(&self) -> &cpal::Host {
        &self.host
    }

    pub(crate) fn clone_inner(&self) -> Arc<cpal::Host> {
        Arc::clone(&self.host)
    }

    fn get_input_device(&self, device_id: Option<&str>) -> Result<Device, DeviceError> {
        self.get_device(device_id, DeviceDirection::Input, |host| {
            host.default_input_device()
        })
    }

    fn get_output_device(&self, device_id: Option<&str>) -> Result<Device, DeviceError> {
        self.get_device(device_id, DeviceDirection::Output, |host| {
            host.default_output_device()
        })
    }

    /// An ID that does not resolve is an error. A caller with a saved ID that may
    /// be stale must replace it first.
    fn get_device<F>(
        &self,
        device_id: Option<&str>,
        direction: DeviceDirection,
        default_device: F,
    ) -> Result<Device, DeviceError>
    where
        F: FnOnce(&cpal::Host) -> Option<Device>,
    {
        if let Some(id) = device_id {
            let parsed = id
                .parse::<DeviceId>()
                .map_err(|parse| DeviceError::InvalidDeviceId {
                    direction,
                    id: id.to_string(),
                    parse,
                })?;

            return self
                .inner()
                .device_by_id(&parsed)
                .ok_or(DeviceError::DeviceNotFound {
                    direction,
                    id: id.to_string(),
                });
        }

        default_device(self.inner()).ok_or(DeviceError::NoDefaultDevice { direction })
    }
}

impl Default for CpalAudioHost {
    fn default() -> Self {
        Self::new()
    }
}

impl From<Arc<cpal::Host>> for CpalAudioHost {
    fn from(host: Arc<cpal::Host>) -> Self {
        Self { host }
    }
}

impl fmt::Debug for CpalAudioHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpalAudioHost").finish()
    }
}

impl AudioHost for CpalAudioHost {
    type InputStream = Stream;
    type OutputStream = Stream;

    fn list_all_devices(&self) -> Result<AudioDeviceList, DeviceError> {
        let input_devices = self
            .inner()
            .input_devices()
            .map_err(DeviceError::EnumerateInput)?;
        let output_devices = self
            .inner()
            .output_devices()
            .map_err(DeviceError::EnumerateOutput)?;

        Ok(AudioDeviceList {
            input_devices: input_devices.filter_map(|d| device_to_info(&d)).collect(),
            output_devices: output_devices.filter_map(|d| device_to_info(&d)).collect(),
        })
    }

    fn input_sample_rate(&self, device_id: Option<&str>) -> Result<u32, DeviceError> {
        let input_device = self.get_input_device(device_id)?;
        input_device
            .default_input_config()
            .map(|c| c.sample_rate())
            .map_err(|source| DeviceError::DefaultConfig {
                direction: DeviceDirection::Input,
                source,
            })
    }

    #[cfg(not(target_family = "wasm"))]
    fn open_input(
        &self,
        device_id: Option<&str>,
        error_callback: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioInput + Send + 'static, u32, Self::InputStream), DeviceError> {
        let input_device = self.get_input_device(device_id)?;
        let config =
            input_device
                .default_input_config()
                .map_err(|source| DeviceError::DefaultConfig {
                    direction: DeviceDirection::Input,
                    source,
                })?;

        let device_sample_rate = config.sample_rate();
        let (input_producer, input_consumer) =
            RingBuffer::<f32>::new(ring_frames(device_sample_rate));
        let input_notify = Arc::new(Condvar::new());
        let input_sender = RingBufferSender::new(input_producer, input_notify.clone());
        let processor_input = RingBufferInput::new(input_consumer, input_notify);

        let stream = open_input_stream(&input_device, config, input_sender, error_callback)?;
        Ok((processor_input, device_sample_rate, stream))
    }

    fn open_output(
        &self,
        device_id: Option<&str>,
        error_callback: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioOutput + Send + 'static, u32, Self::OutputStream), DeviceError> {
        let output_device = self.get_output_device(device_id)?;
        let output_config =
            output_device
                .default_output_config()
                .map_err(|source| DeviceError::DefaultConfig {
                    direction: DeviceDirection::Output,
                    source,
                })?;

        let device_sample_rate = output_config.sample_rate();
        let (output_producer, output_consumer) =
            RingBuffer::<f32>::new(ring_frames(device_sample_rate));

        let stream = open_output_stream(
            &output_device,
            output_config,
            output_consumer,
            error_callback,
        )?;
        Ok((
            RingBufferOutput::new(output_producer),
            device_sample_rate,
            stream,
        ))
    }
}
