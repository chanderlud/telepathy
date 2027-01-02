use crate::engine::error::{AudioStreamDirection, AudioStreamError};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use telepathy_audio::CpalError;
#[cfg(not(target_family = "wasm"))]
use telepathy_audio::CpalErrorKind;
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
    /// Asks for a new stream in place of this one. The browser cannot open one.
    #[cfg(not(target_family = "wasm"))]
    reopen: Arc<dyn Fn() + Send + Sync>,
}

impl StreamReporter {
    /// `retired` is set once the stream is no longer in use.
    pub(super) fn new(
        direction: AudioStreamDirection,
        retired: Arc<AtomicBool>,
        errors: UnboundedSender<AudioStreamError>,
        end_call: Arc<Notify>,
        #[cfg(not(target_family = "wasm"))] reopen: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self {
            direction,
            retired,
            errors,
            end_call,
            #[cfg(not(target_family = "wasm"))]
            reopen,
        }
    }

    pub(super) fn retired(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.retired)
    }

    pub(super) fn device_error(&self, error: &CpalError) {
        if is_stream_diagnostic(error) {
            warn!(direction = ?self.direction, %error, "audio_stream_diagnostic");
            return;
        }
        #[cfg(not(target_family = "wasm"))]
        if error.kind() == CpalErrorKind::StreamInvalidated {
            // One change of the device can invalidate a stream several times.
            if !self.retired.swap(true, Relaxed) {
                warn!(direction = ?self.direction, %error, "audio_stream_invalidated");
                (self.reopen)();
            }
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

    pub(super) fn report(&self, message: String) {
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
