mod cancelled;
mod connecting;
mod dropped_during_setup;
mod shutdown;

use crate::harness::{CallbackCapturingAudioHost, ClientHarness};
use crate::room::call_slot::call_slot;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{AudioDeviceList, AudioHost, DeviceError};
use telepathy_audio::io::StreamErrorCallback;
use telepathy_audio::processor::{AudioInput, AudioOutput};
use telepathy_core::engine::call::slot::CallSlotState;
use tokio::sync::Notify;
use tokio::time::timeout;

/// Bound on steps that take milliseconds, so a wedged controller fails the test's own
/// assertion before nextest's 60 s slow timeout.
const ORPHAN_STEP_BOUND: Duration = Duration::from_secs(8);

/// Parks the `open_input` that the room controller waits for.
#[derive(Clone, Default)]
struct InputOpenGate {
    entered: Arc<AtomicBool>,
    entered_notify: Arc<Notify>,
    released: Arc<(Mutex<bool>, Condvar)>,
}

impl InputOpenGate {
    fn wait(&self) {
        if !self.entered.swap(true, Ordering::SeqCst) {
            self.entered_notify.notify_one();
        }
        let (released, wake) = &*self.released;
        let mut released = released.lock().unwrap();
        while !*released {
            released = wake.wait(released).unwrap();
        }
    }

    fn release(&self) {
        let (released, wake) = &*self.released;
        *released.lock().unwrap() = true;
        wake.notify_all();
    }

    fn was_entered(&self) -> bool {
        self.entered.load(Ordering::SeqCst)
    }

    /// Returns false if the slot became idle before any controller entered `open_input`.
    async fn wait_entered_or_slot_idle<H>(&self, client: &ClientHarness<H>) -> bool
    where
        H: AudioHost + Send + Sync + Clone + 'static,
    {
        let wait = async {
            loop {
                let entered = self.entered_notify.notified();
                tokio::pin!(entered);
                entered.as_mut().enable();
                if self.entered.load(Ordering::SeqCst) {
                    return true;
                }
                if call_slot(client).state == CallSlotState::Idle {
                    return false;
                }
                entered.await;
            }
        };
        timeout(ORPHAN_STEP_BOUND, wait).await.unwrap_or_else(|_| {
            panic!(
                "the orphaned controller must either enter open_input or release the slot; slot={:?}",
                call_slot(client)
            )
        })
    }
}

/// A `CallbackCapturingAudioHost` whose `open_input` parks on [`InputOpenGate`].
#[derive(Clone)]
struct InputOpenGatedHost {
    inner: CallbackCapturingAudioHost,
    input_open_gate: InputOpenGate,
}

impl AudioHost for InputOpenGatedHost {
    type InputStream = <CallbackCapturingAudioHost as AudioHost>::InputStream;
    type OutputStream = <CallbackCapturingAudioHost as AudioHost>::OutputStream;

    fn list_all_devices(&self) -> Result<AudioDeviceList, DeviceError> {
        self.inner.list_all_devices()
    }

    fn input_sample_rate(&self, device_id: Option<&str>) -> Result<u32, DeviceError> {
        self.inner.input_sample_rate(device_id)
    }

    #[cfg(not(target_family = "wasm"))]
    fn open_input(
        &self,
        device_id: Option<&str>,
        error_callback: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioInput + Send + 'static, u32, Self::InputStream), DeviceError> {
        self.input_open_gate.wait();
        self.inner.open_input(device_id, error_callback)
    }

    fn open_output(
        &self,
        device_id: Option<&str>,
        error_callback: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioOutput + Send + 'static, u32, Self::OutputStream), DeviceError> {
        self.inner.open_output(device_id, error_callback)
    }
}
