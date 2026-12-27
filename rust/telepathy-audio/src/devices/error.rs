use crate::devices::DeviceDirection;
use cpal::{SampleFormat, StreamConfig};
use std::fmt;

/// Errors raised by device enumeration, selection, and stream construction.
#[derive(Debug)]
pub enum DeviceError {
    DeviceNotFound {
        direction: DeviceDirection,
        id: String,
    },
    NoDefaultDevice {
        direction: DeviceDirection,
    },
    EnumerateInput(cpal::Error),
    EnumerateOutput(cpal::Error),
    InvalidDeviceId {
        direction: DeviceDirection,
        id: String,
        parse: cpal::Error,
    },
    /// The device's default stream config uses a sample format this crate cannot handle.
    UnsupportedSampleFormat {
        direction: DeviceDirection,
        sample_format: SampleFormat,
    },
    DefaultConfig {
        direction: DeviceDirection,
        source: cpal::Error,
    },
    BuildInputStream {
        config: Option<StreamConfig>,
        source: cpal::Error,
    },
    BuildOutputStream {
        config: Option<StreamConfig>,
        source: cpal::Error,
    },
    StreamPlay {
        direction: DeviceDirection,
        source: cpal::Error,
    },
    /// Catch-all for CPAL failures that don't fit the contextual variants above.
    Other {
        operation: &'static str,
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
