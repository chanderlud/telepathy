use crate::devices::DeviceDirection;
use cpal::{SampleFormat, StreamConfig};
use std::fmt;

/// Errors raised by device enumeration, selection, and stream construction.
#[derive(Debug)]
#[non_exhaustive]
pub enum DeviceError {
    /// No device has this ID, for example because it was unplugged.
    DeviceNotFound {
        /// The kind of device that was requested.
        direction: DeviceDirection,
        /// The ID that was requested.
        id: String,
    },
    /// The system has no default device.
    NoDefaultDevice {
        /// The kind of device that was requested.
        direction: DeviceDirection,
    },
    /// The input devices could not be listed.
    EnumerateInput(cpal::Error),
    /// The output devices could not be listed.
    EnumerateOutput(cpal::Error),
    /// The ID is not in cpal's format.
    InvalidDeviceId {
        /// The kind of device that was requested.
        direction: DeviceDirection,
        /// The ID that was requested.
        id: String,
        /// Why cpal refused the ID.
        parse: cpal::Error,
    },
    /// The device's default stream config uses a sample format this crate cannot handle.
    UnsupportedSampleFormat {
        /// The kind of device.
        direction: DeviceDirection,
        /// The device's default format.
        sample_format: SampleFormat,
    },
    /// The device did not report its default stream config.
    DefaultConfig {
        /// The kind of device.
        direction: DeviceDirection,
        /// The error from cpal.
        source: cpal::Error,
    },
    /// The input stream could not be opened.
    BuildInputStream {
        /// The config that the stream was opened with.
        config: Option<StreamConfig>,
        /// The error from cpal.
        source: cpal::Error,
    },
    /// The output stream could not be opened.
    BuildOutputStream {
        /// The config that the stream was opened with.
        config: Option<StreamConfig>,
        /// The error from cpal.
        source: cpal::Error,
    },
    /// The stream was opened but did not start.
    StreamPlay {
        /// The kind of device.
        direction: DeviceDirection,
        /// The error from cpal.
        source: cpal::Error,
    },
    /// Catch-all for CPAL failures that don't fit the contextual variants above.
    Other {
        /// What failed, for the message.
        operation: &'static str,
        /// The error from cpal.
        source: cpal::Error,
    },
    /// No output device was available for an audio playback operation.
    NoOutputDevice,
}

impl fmt::Display for DeviceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DeviceError::DeviceNotFound { direction, id } => {
                write!(f, "{} device not found: {}", direction, id)
            }
            DeviceError::NoDefaultDevice { direction } => {
                write!(f, "no default {} device available", direction)
            }
            DeviceError::EnumerateInput(source) => {
                write!(f, "failed to enumerate input devices: {}", source)
            }
            DeviceError::EnumerateOutput(source) => {
                write!(f, "failed to enumerate output devices: {}", source)
            }
            DeviceError::InvalidDeviceId { direction, id, .. } => {
                write!(
                    f,
                    "invalid {} device ID {:?} (could not be parsed by CPAL)",
                    direction, id
                )
            }
            DeviceError::UnsupportedSampleFormat {
                direction,
                sample_format,
            } => {
                write!(
                    f,
                    "unsupported sample format {:?} for {} device",
                    sample_format, direction
                )
            }
            DeviceError::DefaultConfig {
                direction, source, ..
            } => {
                write!(
                    f,
                    "failed to obtain default {} stream config: {}",
                    direction, source
                )
            }
            DeviceError::BuildInputStream { source, .. } => {
                write!(f, "failed to build input stream: {}", source)
            }
            DeviceError::BuildOutputStream { source, .. } => {
                write!(f, "failed to build output stream: {}", source)
            }
            DeviceError::StreamPlay { direction, source } => {
                write!(
                    f,
                    "failed to start {} stream playback: {}",
                    direction, source
                )
            }
            DeviceError::Other { operation, source } => {
                write!(f, "cpal error during {}: {}", operation, source)
            }
            DeviceError::NoOutputDevice => {
                write!(f, "no output device available")
            }
        }
    }
}

impl std::error::Error for DeviceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            DeviceError::EnumerateInput(source)
            | DeviceError::EnumerateOutput(source)
            | DeviceError::DefaultConfig { source, .. }
            | DeviceError::BuildInputStream { source, .. }
            | DeviceError::BuildOutputStream { source, .. }
            | DeviceError::StreamPlay { source, .. }
            | DeviceError::Other { source, .. } => Some(source),
            DeviceError::InvalidDeviceId { parse, .. } => Some(parse),
            DeviceError::DeviceNotFound { .. }
            | DeviceError::NoDefaultDevice { .. }
            | DeviceError::UnsupportedSampleFormat { .. }
            | DeviceError::NoOutputDevice => None,
        }
    }
}
