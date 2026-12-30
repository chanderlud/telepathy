use crate::sea::codec::SeaError;

/// Failures raised by audio processing (resampling, decoding, conversion).
#[derive(Debug)]
pub enum ProcessingError {
    ResamplerConstruction(rubato::ResamplerConstructionError),
    Resample(rubato::ResampleError),
    Buffer(audioadapter_buffers::SizeError),
    Slice(std::array::TryFromSliceError),
    Codec(SeaError),
    ResamplerZeroChannels,
    /// A processor thread panicked.
    Panicked(String),
}

impl std::fmt::Display for ProcessingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProcessingError::ResamplerConstruction(err) => {
                write!(f, "resampler construction error: {}", err)
            }
            ProcessingError::Resample(err) => write!(f, "resample error: {}", err),
            ProcessingError::Buffer(err) => write!(f, "audio buffer error: {}", err),
            ProcessingError::Slice(err) => write!(f, "slice conversion error: {}", err),
            ProcessingError::Codec(err) => write!(f, "codec error: {}", err),
            ProcessingError::ResamplerZeroChannels => {
                write!(f, "resampler requires > 0 channels")
            }
            ProcessingError::Panicked(message) => write!(f, "processor panicked: {}", message),
        }
    }
}

impl std::error::Error for ProcessingError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ProcessingError::ResamplerConstruction(err) => Some(err),
            ProcessingError::Resample(err) => Some(err),
            ProcessingError::Buffer(err) => Some(err),
            ProcessingError::Slice(err) => Some(err),
            ProcessingError::Codec(err) => Some(err),
            ProcessingError::ResamplerZeroChannels | ProcessingError::Panicked(_) => None,
        }
    }
}
