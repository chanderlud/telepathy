//! Implementation details that may change between versions without notice.

pub mod processing;
pub mod processor;
pub mod state;
pub(crate) mod thread;
pub mod traits;
pub mod utils;

use nnnoiseless::FRAME_SIZE;

/// the maximum size in bytes of an audio frame
pub const NETWORK_FRAME: usize = FRAME_SIZE * size_of::<i16>();
