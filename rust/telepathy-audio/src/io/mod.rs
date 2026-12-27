//! Audio capture and playback streams.

pub mod input;
pub mod output;
pub mod traits;

pub use input::{AudioInputBuilder, AudioInputHandle, CodecBitrateMode};
pub use output::{AudioOutputBuilder, AudioOutputHandle};
pub use traits::{AudioDataSink, AudioDataSource};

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

/// Makes a stream `Send` and `Sync` on the web, where `cpal::Stream` is neither.
#[allow(unused)]
pub struct SendStream(pub(crate) cpal::Stream);
unsafe impl Send for SendStream {}
unsafe impl Sync for SendStream {}
