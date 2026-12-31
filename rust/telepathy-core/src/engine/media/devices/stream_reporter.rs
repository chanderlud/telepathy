use crate::engine::error::{AudioStreamDirection, AudioStreamError};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use telepathy_audio::CpalError;
use telepathy_audio::error::is_stream_diagnostic;
use telepathy_audio::io::ProcessorEnd;
use tokio::sync::Notify;
use tokio::sync::mpsc::UnboundedSender;
use tracing::{debug, error, warn};

/// Reports the failure of one stream, in its device or in its processor thread,
/// to the call or room that opened it.
#[derive(Clone)]
pub(super) struct StreamReporter {
    direction: AudioStreamDirection,
    retired: Arc<AtomicBool>,
    errors: UnboundedSender<AudioStreamError>,
    end_call: Arc<Notify>,
}

impl StreamReporter {
    pub(super) fn new(
        direction: AudioStreamDirection,
        errors: UnboundedSender<AudioStreamError>,
        end_call: Arc<Notify>,
    ) -> Self {
        Self {
            direction,
            retired: Arc::default(),
            errors,
            end_call,
        }
    }

    /// Marks the stream as no longer in use once it drops.
    pub(super) fn retirement(&self) -> StreamRetirement {
        StreamRetirement(Arc::clone(&self.retired))
    }

    pub(super) fn device_error(&self, error: &CpalError) {
        if is_stream_diagnostic(error) {
            warn!(direction = ?self.direction, %error, "audio_stream_diagnostic");
            return;
        }
        self.report(error.to_string());
    }

    pub(super) fn processor_exit(
        &self,
        exit: std::result::Result<ProcessorEnd, telepathy_audio::Error>,
    ) {
        match exit {
            // The network side let go of the stream, because its peer left or
            // its call ended.
            Ok(ProcessorEnd::ChannelClosed) => {}
            Ok(ProcessorEnd::DeviceEnded) => self.report("the device stopped".to_string()),
            Err(error) => self.report(error.to_string()),
        }
    }

    fn report(&self, message: String) {
        if self.retired.load(Relaxed) {
            debug!(direction = ?self.direction, message, "retired_audio_stream_ended");
            return;
        }
        error!(direction = ?self.direction, message, "audio_stream_failed");
        let error = AudioStreamError::new(self.direction, message, Arc::clone(&self.retired));
        if self.errors.send(error).is_err() {
            self.end_call.notify_one();
        }
    }
}

pub(super) struct StreamRetirement(Arc<AtomicBool>);

impl Drop for StreamRetirement {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}
