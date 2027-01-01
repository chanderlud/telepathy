use std::fmt;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum SeaError {
    InvalidParameters,
    InvalidFile,
    InvalidFrame,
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
