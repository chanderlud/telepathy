use bytes::Bytes;

/// Receives each processed frame, encoded or raw, on the input processor thread.
pub trait AudioDataSink: Send + 'static {
    fn send(&self, data: Bytes) -> Result<(), ClosedOrFailed>;
}

impl AudioDataSink for Box<dyn Fn(Bytes) + Send + 'static> {
    fn send(&self, data: Bytes) -> Result<(), ClosedOrFailed> {
        self(data);
        Ok(())
    }
}

/// Supplies the frames to play, encoded or raw, on the output processor thread.
pub trait AudioDataSource: Send + 'static {
    /// Blocks until the next frame arrives.
    fn recv(&self) -> Result<Bytes, ClosedOrFailed>;
}

impl AudioDataSource for Box<dyn AudioDataSource> {
    fn recv(&self) -> Result<Bytes, ClosedOrFailed> {
        (**self).recv()
    }
}

pub enum ClosedOrFailed {
    Closed,
    Failed(std::io::Error),
}
