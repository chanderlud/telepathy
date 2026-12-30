//! Real-time audio capture, processing and playback.
//!
//! [`io`] builds input and output streams, [`player`] plays files and [`devices`]
//! lists devices. The README has examples and the setup that the web needs.

pub mod adapters;
pub mod devices;
pub mod error;
pub mod io;
pub mod player;

#[doc(hidden)]
pub mod constants;
#[doc(hidden)]
pub mod dsp;
#[doc(hidden)]
pub mod processor;
#[doc(hidden)]
pub mod sea;

mod format;
mod platform;

pub use constants::FRAME_SIZE;
pub use cpal::{Error as CpalError, ErrorKind as CpalErrorKind};
pub use error::{
    AudioFileError, ChannelError, ConfigError, Error, ProcessingError, StreamError, TaskError,
};
#[cfg(target_family = "wasm")]
pub use error::{SpawnFailureReason, WasmError};

#[cfg(target_family = "wasm")]
pub use platform::web_audio::WebAudioWrapper;

pub use cpal::{Host, Stream};
pub use nnnoiseless::RnnModel;
