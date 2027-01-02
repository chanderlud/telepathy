use std::fmt;

/// Why the SEA codec refused its input.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SeaError {
    /// The encoder settings, channel count or sample rate are out of range.
    InvalidParameters,
    /// The file header is damaged, or describes a file that this crate cannot read.
    InvalidFile,
    /// The frame is damaged, or was encoded for another header.
    InvalidFrame,
    /// The header has a version other than 1.
    UnsupportedVersion,
}

impl fmt::Display for SeaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SeaError::InvalidParameters => f.write_str("invalid SEA parameters"),
            SeaError::InvalidFile => f.write_str("invalid SEA file"),
            SeaError::InvalidFrame => f.write_str("invalid SEA frame"),
            SeaError::UnsupportedVersion => f.write_str("unsupported SEA version"),
        }
    }
}

impl std::error::Error for SeaError {}
