//! The web build's microphone, from when the call opens it until its audio takes it.

use super::{CallId, CallSlot, CallSlotState};
use telepathy_audio::WebAudioWrapper;

impl CallSlot {
    /// Gives the call `id` the microphone it opened, or closes the input when the call no
    /// longer needs one. An active call has taken its input already. A held call has no
    /// audio, and the browser would show that it records.
    pub(crate) fn install_web_input(&self, id: CallId, input: WebAudioWrapper) {
        let mut current = self.lock();
        let is_set_up = !matches!(
            current.snapshot().state,
            CallSlotState::ActiveDirect | CallSlotState::AwaitingRedrive
        );
        if current.is_current(id) && is_set_up && current.web_input.is_none() {
            current.web_input = Some(input);
            return;
        }
        // Closing the input calls into the browser, so the lock goes first.
        drop(current);
        drop(input);
    }

    /// Takes the microphone for the audio of the call `id`, if that is still the call.
    pub(crate) fn take_web_input(&self, id: CallId) -> Option<WebAudioWrapper> {
        let mut current = self.lock();
        if !current.is_current(id) {
            return None;
        }
        current.web_input.take()
    }

    pub(crate) fn web_input_sample_rate(&self) -> Option<u32> {
        let current = self.lock();
        current.web_input.as_ref().map(WebAudioWrapper::sample_rate)
    }
}
