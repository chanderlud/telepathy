use cpal::SupportedStreamConfig;

/// Failures to build or start the player's output stream.
#[derive(Debug)]
pub enum StreamError {
    BuildOutputStream {
        config: Option<SupportedStreamConfig>,
        source: cpal::Error,
    },
    Play {
        direction: StreamDirection,
        source: cpal::Error,
    },
}

impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StreamError::BuildOutputStream { source, .. } => {
                write!(f, "failed to build output stream: {}", source)
            }
            StreamError::Play { direction, source } => {
                write!(
                    f,
                    "failed to start {} stream playback: {}",
                    direction, source
                )
            }
        }
    }
}

impl std::error::Error for StreamError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StreamError::BuildOutputStream { source, .. } | StreamError::Play { source, .. } => {
                Some(source)
            }
        }
    }
}

/// Whether a stream failure refers to an input or output stream.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum StreamDirection {
    Input,
    Output,
}

impl std::fmt::Display for StreamDirection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StreamDirection::Input => f.write_str("input"),
            StreamDirection::Output => f.write_str("output"),
        }
    }
}

/// Conditions that cpal reports through the error callback while the stream keeps
/// running. `RealtimeDenied` means that the audio thread continues at normal priority,
/// `Xrun` that it missed a buffer deadline, and `DeviceChanged` that the stream moved to
/// another device.
pub fn is_stream_diagnostic(error: &cpal::Error) -> bool {
    matches!(
        error.kind(),
        cpal::ErrorKind::RealtimeDenied | cpal::ErrorKind::Xrun | cpal::ErrorKind::DeviceChanged
    )
}
