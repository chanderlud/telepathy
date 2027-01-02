use bytes::Bytes;

/// Receives each processed frame, encoded or raw, on the input processor thread. Any
/// channel can implement it.
///
/// ```
/// use std::sync::mpsc;
/// use telepathy_audio::Bytes;
/// use telepathy_audio::io::{AudioDataSink, ClosedOrFailed};
///
/// struct Sink(mpsc::Sender<Bytes>);
///
/// impl AudioDataSink for Sink {
///     fn send(&self, data: Bytes) -> Result<(), ClosedOrFailed> {
///         self.0.send(data).map_err(|_| ClosedOrFailed::Closed)
///     }
/// }
/// ```
pub trait AudioDataSink: Send + 'static {
    /// Number of zero bytes to reserve before each frame for a transport header.
    /// The processor reads this once when the stream starts.
    fn header_size(&self) -> usize {
        0
    }

    /// Takes one frame. Samples are dropped if this blocks for longer than the capture
    /// buffer lasts, which is at least 200 ms.
    fn send(&self, data: Bytes) -> Result<(), ClosedOrFailed>;
}

impl AudioDataSink for Box<dyn Fn(Bytes) + Send + 'static> {
    fn send(&self, data: Bytes) -> Result<(), ClosedOrFailed> {
        self(data);
        Ok(())
    }
}

/// Supplies the frames to play, encoded or raw, on the output processor thread. The
/// output plays silence while no frame arrives.
pub trait AudioDataSource: Send + 'static {
    /// Blocks until the next frame arrives.
    fn recv(&self) -> Result<Bytes, ClosedOrFailed>;
}

impl AudioDataSource for Box<dyn AudioDataSource> {
    fn recv(&self) -> Result<Bytes, ClosedOrFailed> {
        (**self).recv()
    }
}

/// Why a sink or source stopped, which ends the stream's processor.
pub enum ClosedOrFailed {
    /// The other end is gone. The processor ends without an error.
    Closed,
    /// The processor ends with this error.
    Failed(std::io::Error),
}
