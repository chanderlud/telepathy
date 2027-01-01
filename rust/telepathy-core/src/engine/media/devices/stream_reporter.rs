use crate::engine::error::{AudioStreamDirection, AudioStreamError};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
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
    staging: Option<Staging>,
}

impl StreamReporter {
    pub(super) fn new(
        direction: AudioStreamDirection,
        errors: UnboundedSender<AudioStreamError>,
        end_call: Arc<Notify>,
        staging: Option<Staging>,
    ) -> Self {
        Self {
            direction,
            retired: Arc::default(),
            errors,
            end_call,
            staging,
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
        if let Some(staging) = &self.staging
            && staging.record_failure(&error)
        {
            return;
        }
        if self.errors.send(error).is_err() {
            self.end_call.notify_one();
        }
    }
}

pub(super) struct StreamRetirement(Arc<AtomicBool>);

impl StreamRetirement {
    pub(super) fn retire(&self) {
        self.0.store(true, Relaxed);
    }
}

impl Drop for StreamRetirement {
    fn drop(&mut self) {
        self.retire();
    }
}

/// A replacement can fail in a driver callback before open returns. Until every
/// replacement is ready those errors belong to the selection, not the call.
#[derive(Clone)]
pub(super) struct Staging(Arc<Mutex<SwitchState>>);

impl Staging {
    pub(super) fn new() -> Self {
        Self(Arc::new(Mutex::new(SwitchState::Opening(Vec::new()))))
    }

    fn record_failure(&self, error: &AudioStreamError) -> bool {
        let mut state = self.0.lock().unwrap();
        let SwitchState::Opening(failures) = &mut *state else {
            return false;
        };
        if !failures.iter().any(|earlier| earlier.same_stream(error)) {
            failures.push(error.clone());
        }
        true
    }

    pub(super) fn commit(self) -> crate::engine::Result<()> {
        let mut state = self.0.lock().unwrap();
        if let SwitchState::Opening(failures) = &*state
            && let Some(error) = failures.iter().find(|error| !error.is_retired())
        {
            return Err(error.clone().into_error_kind().into());
        }
        *state = SwitchState::Active;
        Ok(())
    }
}

enum SwitchState {
    Opening(Vec<AudioStreamError>),
    Active,
}
