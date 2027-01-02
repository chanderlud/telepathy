//! Capture and playback streams.
//!
//! [`AudioInputBuilder`] sends processed microphone frames to an [`AudioDataSink`], and
//! [`AudioOutputBuilder`] plays the frames of an [`AudioDataSource`]. Every raw frame is
//! [`FRAME_SIZE`](crate::FRAME_SIZE) mono samples as native-endian `i16` bytes.

pub mod adapters;
mod input;
mod live_input;
mod output;
mod traits;

pub use input::{AudioInputBuilder, AudioInputHandle, CodecBitrateMode};
pub use live_input::LiveInput;
pub(crate) use live_input::{DENOISE_SAMPLE_RATE, LiveInputSettings};
pub use output::{AudioOutputBuilder, AudioOutputHandle};
pub use traits::{AudioDataSink, AudioDataSource, ClosedOrFailed};

/// Receives the errors that a device reports while its stream runs.
pub type StreamErrorCallback = Box<dyn FnMut(cpal::Error) + Send + 'static>;

/// Told how a stream's processor thread ended, including by a panic. A web
/// build aborts on a panic, so there it hears only of the other endings.
pub(crate) type ProcessorExitCallback =
    Box<dyn FnOnce(Result<ProcessorEnd, crate::error::Error>) + Send + 'static>;

/// Why an audio processor stopped without an error.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProcessorEnd {
    /// The capture device stopped delivering samples. Expected only once the
    /// input handle was dropped.
    DeviceEnded,
    /// The sink or source the stream was built with closed.
    ChannelClosed,
}
