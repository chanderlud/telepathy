//! The browser opens the microphone before the call is set up, because it may ask the user.

use super::AudioDevices;
use crate::engine::Result;
use crate::engine::call::slot::{CallId, CallSlot};
#[cfg(target_family = "wasm")]
use std::sync::Arc;
#[cfg(target_family = "wasm")]
use telepathy_audio::WebAudioWrapper;
use telepathy_audio::devices::AudioHost;

impl<H: AudioHost + Clone + Send + 'static> AudioDevices<H> {
    /// Opens the microphone for `owner` unless the call slot already holds one, and
    /// returns its sample rate. An owner that lost the slot meanwhile gets no error,
    /// because its negotiation checks that itself.
    #[cfg(target_family = "wasm")]
    pub(super) async fn ensure_web_input(&self, owner: Option<CallId>) -> Result<u32> {
        if let Some(sample_rate) = self.call_slot.web_input_sample_rate() {
            return Ok(sample_rate);
        }
        let wrapper = open_web_input().await?;
        let sample_rate = wrapper.sample_rate();
        if let Some(owner) = owner {
            self.call_slot.install_web_input(owner, wrapper);
        }
        Ok(sample_rate)
    }

    /// Opens the input a public start needs before its directory turn, which
    /// installs it (see [`StagedCallInput`]).
    pub(crate) async fn stage_call_input(&self) -> Result<StagedCallInput> {
        cfg_if::cfg_if! {
            if #[cfg(target_family = "wasm")] {
                let wrapper = open_web_input().await?;
                Ok(StagedCallInput {
                    staged: Arc::new(std::sync::Mutex::new(Some(wrapper))),
                })
            } else {
                Ok(StagedCallInput::default())
            }
        }
    }
}

/// Audio input a public start opened before its directory turn. The turn installs it
/// before it notifies the session, so the session never sets up a call without it. Native
/// builds stage nothing.
#[derive(Clone, Default)]
pub(crate) struct StagedCallInput {
    #[cfg(target_family = "wasm")]
    staged: Arc<std::sync::Mutex<Option<WebAudioWrapper>>>,
}

impl StagedCallInput {
    /// Moves the staged input into the call slot `owner` just acquired. Runs
    /// inside a directory turn, so it never waits.
    #[cfg_attr(not(target_family = "wasm"), expect(unused_variables))]
    pub(crate) fn install(&self, call_slot: &CallSlot, owner: CallId) {
        #[cfg(target_family = "wasm")]
        {
            let staged = self
                .staged
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(input) = staged {
                call_slot.install_web_input(owner, input);
            }
        }
    }
}

/// The error a call gets when the web build has no microphone input to use.
#[cfg(target_family = "wasm")]
pub(super) fn web_input_missing() -> crate::engine::error::Error {
    crate::engine::error::ErrorKind::AudioInputStream("no microphone input is open".to_string())
        .into()
}

/// Opens the microphone, which waits for as long as the browser's prompt stays open. If
/// the caller stops waiting, a microphone that opens later closes at once. The browser
/// calls are not `Send` but the session's task is, so they run on a local task.
#[cfg(target_family = "wasm")]
async fn open_web_input() -> Result<WebAudioWrapper> {
    let (opened, receiver) = tokio::sync::oneshot::channel();
    crate::engine::runtime::spawn_local_task(async move {
        let _ = opened.send(WebAudioWrapper::new().await);
    });
    Ok(receiver.await.map_err(|_| web_input_missing())??)
}
