/// Failures raised by spawned task lifecycles (join/init/teardown).
#[derive(Debug)]
#[non_exhaustive]
pub enum TaskError {
    /// A blocking task panicked or was cancelled.
    Join(tokio::task::JoinError),
    /// A playback task dropped its initialization oneshot without sending a result.
    PlaybackInitChannelClosed,
    /// A WASM oneshot receive failed.
    #[cfg(target_family = "wasm")]
    OneshotReceive(tokio::sync::oneshot::error::RecvError),
}

impl std::fmt::Display for TaskError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TaskError::Join(err) => write!(f, "task join error: {}", err),
            TaskError::PlaybackInitChannelClosed => {
                write!(
                    f,
                    "playback task terminated unexpectedly before initialization"
                )
            }
            #[cfg(target_family = "wasm")]
            TaskError::OneshotReceive(err) => {
                write!(f, "wasm blocking task channel closed: {}", err)
            }
        }
    }
}

impl std::error::Error for TaskError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            TaskError::Join(err) => Some(err),
            #[cfg(target_family = "wasm")]
            TaskError::OneshotReceive(err) => Some(err),
            TaskError::PlaybackInitChannelClosed => None,
        }
    }
}
