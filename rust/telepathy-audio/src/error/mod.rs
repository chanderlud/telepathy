//! The errors of this crate. [`Error`] wraps the others.

mod audio_file;
mod channel;
mod config;
mod processing;
mod stream;
mod task;
#[cfg(target_family = "wasm")]
mod wasm;

pub use audio_file::AudioFileError;
pub use channel::ChannelError;
pub use config::ConfigError;
pub use processing::ProcessingError;
pub use stream::{StreamDirection, StreamError, is_stream_diagnostic};
pub use task::TaskError;
#[cfg(target_family = "wasm")]
pub(crate) use wasm::classify_panic_payload;
#[cfg(target_family = "wasm")]
pub use wasm::{SpawnFailureReason, WasmError};

use crate::devices::DeviceError;
use crate::sea::codec::SeaError;

/// Any failure of this crate.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// A device could not be found, listed or opened.
    Device(DeviceError),
    /// The player's output stream could not be opened or started.
    Stream(StreamError),
    /// Resampling, encoding or decoding failed.
    Processing(ProcessingError),
    /// Audio could not be passed between threads.
    Channel(ChannelError),
    /// A builder is missing a required setting.
    Config(ConfigError),
    /// A background task ended early.
    Task(TaskError),
    /// A WAV or SEA file cannot be used.
    AudioFile(AudioFileError),
    /// The browser refused an operation.
    #[cfg(target_family = "wasm")]
    Wasm(WasmError),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Device(inner) => write!(f, "device error: {}", inner),
            Error::Stream(inner) => write!(f, "stream error: {}", inner),
            Error::Processing(inner) => write!(f, "processing error: {}", inner),
            Error::Channel(inner) => write!(f, "channel error: {}", inner),
            Error::Config(inner) => write!(f, "configuration error: {}", inner),
            Error::Task(inner) => write!(f, "task error: {}", inner),
            Error::AudioFile(inner) => write!(f, "audio file error: {}", inner),
            #[cfg(target_family = "wasm")]
            Error::Wasm(inner) => write!(f, "wasm error: {}", inner),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Device(inner) => Some(inner),
            Error::Stream(inner) => Some(inner),
            Error::Processing(inner) => Some(inner),
            Error::Channel(inner) => Some(inner),
            Error::Config(inner) => Some(inner),
            Error::Task(inner) => Some(inner),
            Error::AudioFile(inner) => Some(inner),
            #[cfg(target_family = "wasm")]
            Error::Wasm(inner) => Some(inner),
        }
    }
}

// ---- Conversions from external errors ----

impl From<DeviceError> for Error {
    fn from(e: DeviceError) -> Self {
        Error::Device(e)
    }
}

impl From<rubato::ResamplerConstructionError> for Error {
    fn from(err: rubato::ResamplerConstructionError) -> Self {
        Error::Processing(ProcessingError::ResamplerConstruction(err))
    }
}

impl From<rubato::ResampleError> for Error {
    fn from(err: rubato::ResampleError) -> Self {
        Error::Processing(ProcessingError::Resample(err))
    }
}

impl From<audioadapter_buffers::SizeError> for Error {
    fn from(err: audioadapter_buffers::SizeError) -> Self {
        Error::Processing(ProcessingError::Buffer(err))
    }
}

impl From<std::array::TryFromSliceError> for Error {
    fn from(err: std::array::TryFromSliceError) -> Self {
        Error::Processing(ProcessingError::Slice(err))
    }
}

impl From<SeaError> for Error {
    fn from(err: SeaError) -> Self {
        Error::Processing(ProcessingError::Codec(err))
    }
}

impl From<rtrb::chunks::ChunkError> for Error {
    fn from(err: rtrb::chunks::ChunkError) -> Self {
        Error::Channel(ChannelError::Chunk(err))
    }
}

impl From<tokio::task::JoinError> for Error {
    fn from(err: tokio::task::JoinError) -> Self {
        Error::Task(TaskError::Join(err))
    }
}

#[cfg(target_family = "wasm")]
impl From<tokio::sync::oneshot::error::RecvError> for Error {
    fn from(err: tokio::sync::oneshot::error::RecvError) -> Self {
        Error::Task(TaskError::OneshotReceive(err))
    }
}

#[cfg(target_family = "wasm")]
impl From<WasmError> for Error {
    fn from(err: WasmError) -> Self {
        Error::Wasm(err)
    }
}

#[cfg(target_family = "wasm")]
impl From<wasm_bindgen::JsValue> for Error {
    fn from(err: wasm_bindgen::JsValue) -> Self {
        Error::Wasm(WasmError::JavaScript(format!("{:?}", err)))
    }
}
