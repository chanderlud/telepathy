//! The processing loops of input and output streams. They block, so each one
//! needs its own thread.

mod input;
mod input_effects;
mod output;
mod ring_buffer;

pub(crate) use input::process_input;
pub use input::{InputProcessorState, MINIMUM_SILENCE_LENGTH, input_processor};
pub(crate) use input_effects::InputEffects;
pub(crate) use output::{DecodeFrames, process_output};
pub use output::{OutputProcessorState, output_processor};
#[cfg(not(target_family = "wasm"))]
pub(crate) use ring_buffer::RingBufferSender;
pub(crate) use ring_buffer::ring_frames;
pub use ring_buffer::{RingBufferInput, RingBufferOutput};

use crate::error::Error;
use nnnoiseless::FRAME_SIZE;

/// the maximum size in bytes of an audio frame
pub const NETWORK_FRAME: usize = FRAME_SIZE * size_of::<i16>();
const PCM_TAG: u8 = 0;
const SEA_TAG: u8 = 1;

/// The captured samples of an input device.
pub trait AudioInput {
    /// Writes the samples that are available to `dst` and returns how many. It blocks
    /// until there is at least one, so zero means the end of the stream.
    fn read_into(&mut self, dst: &mut [f32]) -> Result<usize, Error>;
}

/// The playback buffer of an output device.
pub trait AudioOutput {
    /// Returns true if pushing more audio would overflow / backlog too much.
    fn is_full(&self) -> bool;

    /// Writes as many samples as it can and returns how many it dropped.
    fn write_samples(&mut self, samples: &[f32]) -> Result<usize, Error>;
}
