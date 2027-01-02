use super::{ErrorKind, GoodbyeReason};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

#[derive(Debug, Clone)]
pub struct AudioStreamError {
    pub(super) direction: AudioStreamDirection,
    message: String,
    /// Set once the stream this error came from is no longer in use.
    retired: Arc<AtomicBool>,
}

impl AudioStreamError {
    pub(crate) fn new(
        direction: AudioStreamDirection,
        message: String,
        retired: Arc<AtomicBool>,
    ) -> Self {
        Self {
            direction,
            message,
            retired,
        }
    }

    /// Whether the call or room gave up the stream after it reported this error.
    pub(crate) fn is_retired(&self) -> bool {
        self.retired.load(Relaxed)
    }

    pub(crate) fn same_stream(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.retired, &other.retired)
    }

    pub(crate) fn remote_reason(&self) -> GoodbyeReason {
        GoodbyeReason::AudioDeviceError
    }

    pub(crate) fn into_error_kind(self) -> ErrorKind {
        match self.direction {
            AudioStreamDirection::Input => ErrorKind::AudioInputStream(self.message),
            AudioStreamDirection::Output => ErrorKind::AudioOutputStream(self.message),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AudioStreamDirection {
    Input,
    Output,
}
