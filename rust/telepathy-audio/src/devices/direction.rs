use std::fmt;

/// Whether an error is about an input or an output device.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum DeviceDirection {
    /// A microphone or another capture device.
    Input,
    /// A speaker or another playback device.
    Output,
}

impl fmt::Display for DeviceDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DeviceDirection::Input => f.write_str("input"),
            DeviceDirection::Output => f.write_str("output"),
        }
    }
}
