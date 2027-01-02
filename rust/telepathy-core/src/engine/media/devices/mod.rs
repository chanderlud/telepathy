//! The devices of a call, a room or an audio test.

mod capture;
#[cfg(target_os = "ios")]
mod headset_watch;
mod live_queue;
mod live_stream;
mod loopback;
mod session;
mod stream_reporter;
mod streams;
pub(in crate::engine::media) mod thread;
mod web_input;

use crate::engine::call::slot::CallSlot;
use crate::engine::error::{AudioStreamDirection, ErrorKind};
use crate::engine::media::AudioControls;
use crate::engine::media::devices::thread::{DeviceThread, Failure, Limit};
use crate::engine::{HELLO_TIMEOUT, OFFER_ANSWER_MARGIN, Result};
pub(crate) use live_queue::{InputRoute, OutputRoute, Playback, play};
pub(crate) use loopback::loopback;
pub(crate) use session::AudioSession;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use streams::{ActiveInput, ActiveOutput};
pub(crate) use streams::{InputHelper, OutputHelper};
use telepathy_audio::devices::AudioHost;
use tracing::error;
pub(crate) use web_input::StagedCallInput;

/// How long a device may take to answer. A caller waits this long for its answer, and a
/// setup that waits for the device still ends as an unanswered offer before it.
const DEVICE_LIMIT: Duration = HELLO_TIMEOUT.saturating_add(OFFER_ANSWER_MARGIN);

const ANSWER_LIMIT: Limit = Limit::Return(DEVICE_LIMIT);

/// macOS holds the call that opens the microphone for as long as it asks the user for it,
/// so there the limit ends when that call starts.
const MICROPHONE_OPEN_LIMIT: Limit = if cfg!(target_os = "macos") {
    Limit::Start(DEVICE_LIMIT)
} else {
    ANSWER_LIMIT
};

struct Routes<H: AudioHost> {
    input: Mutex<Weak<ActiveInput<H::InputStream>>>,
    outputs: Mutex<Vec<Weak<ActiveOutput<H::OutputStream>>>>,
}

/// Device access for a call or room. Workers share live controls without
/// retaining the runtime or session directory.
#[derive(Clone)]
pub(crate) struct AudioDevices<H: AudioHost> {
    routes: Arc<Routes<H>>,
    host: H,
    pub(crate) controls: Arc<AudioControls>,
    /// Opens and closes the streams, so that no call waits in the driver itself.
    thread: DeviceThread,
    pub(super) microphone_open_limit: Limit,
    /// Holds the web build's microphone until the owning call's audio starts.
    #[cfg(target_family = "wasm")]
    call_slot: CallSlot,
}

impl<H: AudioHost + Clone + Send + 'static> AudioDevices<H> {
    #[cfg_attr(not(target_family = "wasm"), expect(unused_variables))]
    pub(crate) fn new(host: H, controls: Arc<AudioControls>, call_slot: &CallSlot) -> Self {
        Self {
            routes: Arc::new(Routes {
                input: Mutex::default(),
                outputs: Mutex::default(),
            }),
            host,
            controls,
            thread: DeviceThread::default(),
            microphone_open_limit: MICROPHONE_OPEN_LIMIT,
            #[cfg(target_family = "wasm")]
            call_slot: call_slot.clone(),
        }
    }

    pub(crate) fn list(&self) -> Result<telepathy_audio::devices::AudioDeviceList> {
        Ok(self.host.list_all_devices()?)
    }

    /// Resolves when the streams and sessions that were dropped so far are closed. It
    /// gives up after three seconds, and does not wait behind a driver call that nobody
    /// waits for any more.
    pub(crate) async fn streams_closed(&self) {
        self.thread.closed().await;
    }
}

/// The error of a call whose device thread gave it no result.
fn device_failure(failure: Failure) -> crate::engine::error::Error {
    error!(?failure, "audio_device_call_failed");
    match failure {
        Failure::Unresponsive(AudioStreamDirection::Input) => {
            ErrorKind::MicrophoneUnresponsive.into()
        }
        Failure::Unresponsive(AudioStreamDirection::Output) => {
            ErrorKind::SpeakerUnresponsive.into()
        }
        Failure::NoThread => ErrorKind::AudioThreadNotStarted.into(),
    }
}

#[cfg(test)]
mod tests;
