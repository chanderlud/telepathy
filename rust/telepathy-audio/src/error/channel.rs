/// Failures raised by inter-thread channel/ring-buffer operations.
#[derive(Debug)]
#[non_exhaustive]
pub enum ChannelError {
    /// A ring buffer had fewer free or filled slots than requested.
    Chunk(rtrb::chunks::ChunkError),
    /// Blocking ring-buffer write canceled via the cancellation flag.
    BlockingWriteCanceled,
    /// The consumer side of a ring buffer was dropped before the producer finished.
    ConsumerAbandoned,
    /// A data source returned an `io::Error` from `recv`.
    DataSourceFailed(std::io::Error),
    /// A data sink returned an `io::Error` from `send`.
    DataSinkFailed(std::io::Error),
}

impl std::fmt::Display for ChannelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChannelError::Chunk(err) => write!(f, "chunk error: {}", err),
            ChannelError::BlockingWriteCanceled => write!(f, "blocking ring-buffer write canceled"),
            ChannelError::ConsumerAbandoned => write!(f, "ring-buffer consumer abandoned"),
            ChannelError::DataSourceFailed(err) => {
                write!(f, "audio data source failed: {}", err)
            }
            ChannelError::DataSinkFailed(err) => write!(f, "audio data sink failed: {}", err),
        }
    }
}

impl std::error::Error for ChannelError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ChannelError::Chunk(err) => Some(err),
            ChannelError::DataSourceFailed(err) | ChannelError::DataSinkFailed(err) => Some(err),
            ChannelError::BlockingWriteCanceled | ChannelError::ConsumerAbandoned => None,
        }
    }
}
