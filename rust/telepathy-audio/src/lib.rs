#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]

pub mod devices;
pub mod error;
pub mod io;
pub mod player;
pub mod sea;

#[doc(hidden)]
pub mod dsp;
#[doc(hidden)]
pub mod processor;

mod format;
mod platform;

pub use atomic_float::AtomicF32;
pub use bytes::{Bytes, BytesMut};
pub use cpal;
pub use cpal::{Error as CpalError, ErrorKind as CpalErrorKind};
pub use error::{
    AudioFileError, ChannelError, ConfigError, Error, ProcessingError, StreamError, TaskError,
};
#[cfg(target_family = "wasm")]
pub use error::{SpawnFailureReason, WasmError};

#[cfg(target_family = "wasm")]
pub use platform::web_audio::WebAudioWrapper;

pub use cpal::{Host, Stream};
pub use io::adapters;
pub use nnnoiseless::{FRAME_SIZE, RnnModel};
