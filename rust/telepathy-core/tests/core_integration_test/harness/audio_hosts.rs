use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;
use telepathy_audio::devices::{
    AudioHost, DeviceDirection, DeviceError, MockAudioInput, MockAudioOutput,
};
use telepathy_audio::io::StreamErrorCallback;
use telepathy_audio::processor::{AudioInput, AudioOutput};
use telepathy_audio::{CpalError, CpalErrorKind};
use tokio::sync::Notify;
use tokio::time::sleep;

pub(super) const SEQUENCED_STEP: f32 = 1.0 / 4096.0;

pub(crate) const DEFAULT_SAMPLE_RATE: u32 = 48_000;

pub(crate) const MOCK_DEVICE_ID: &str = "mock";

pub(crate) const STALE_INPUT_DEVICE_ID: &str = "stale-input";

pub(crate) const STALE_OUTPUT_DEVICE_ID: &str = "stale-output";

type DeviceSelectionAttempt = (DeviceSelectionOperation, Option<String>);

#[derive(Debug, Clone)]
pub(crate) struct SequencedInput {
    counter: Arc<AtomicUsize>,
    sample_rate: u32,
}

impl SequencedInput {
    pub(crate) fn new(sample_rate: u32) -> Self {
        Self {
            counter: Arc::new(AtomicUsize::new(1)),
            sample_rate,
        }
    }
}

impl AudioInput for SequencedInput {
    fn read_into(&mut self, dst: &mut [f32]) -> Result<usize, telepathy_audio::Error> {
        let frame_seconds = dst.len() as f64 / self.sample_rate as f64;
        if frame_seconds.is_normal() || frame_seconds > 0.0 {
            thread::sleep(Duration::from_secs_f64(frame_seconds));
        }
        let idx = self.counter.fetch_add(1, Relaxed);
        let dc = idx as f32 * SEQUENCED_STEP;
        dst.fill(dc);
        Ok(dst.len())
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct RecordingOutput {
    log: Arc<Mutex<Vec<usize>>>,
    written: Arc<Notify>,
}

impl RecordingOutput {
    pub(crate) async fn wait_for_frames(&self, count: usize) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while self.log.lock().unwrap().len() < count {
                self.written.notified().await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "expected {count} frames, got {}",
                self.log.lock().unwrap().len()
            )
        });
    }

    pub(crate) fn frames(&self) -> Vec<usize> {
        self.log.lock().unwrap().clone()
    }
}

impl AudioOutput for RecordingOutput {
    fn is_full(&self) -> bool {
        false
    }

    fn write_samples(&mut self, samples: &[f32]) -> Result<usize, telepathy_audio::Error> {
        let idx = (samples[0] / SEQUENCED_STEP).round() as usize;
        self.log.lock().unwrap().push(idx);
        self.written.notify_one();
        Ok(0)
    }
}

#[derive(Clone)]
pub(crate) struct StreamErrorProbe {
    callback: Arc<Mutex<Option<StreamErrorCallback>>>,
    ready: Arc<Notify>,
}

impl StreamErrorProbe {
    pub(crate) fn new() -> Self {
        Self {
            callback: Arc::new(Mutex::new(None)),
            ready: Arc::new(Notify::new()),
        }
    }

    pub(crate) fn capture(&self, callback: Option<StreamErrorCallback>) {
        *self.callback.lock().unwrap() = callback;
        self.ready.notify_one();
    }

    pub(crate) async fn wait_captured(&self) {
        self.ready.notified().await;
    }

    pub(crate) fn captured(&self) -> bool {
        self.callback.lock().unwrap().is_some()
    }

    pub(crate) fn signal_setup_attempt(&self) {
        self.ready.notify_one();
    }

    pub(crate) async fn wait_setup_attempted(&self) {
        self.ready.notified().await;
    }

    pub(crate) fn trigger(&self, error: CpalError) {
        let mut callback = self
            .callback
            .lock()
            .unwrap()
            .take()
            .expect("stream error callback should be captured before triggering");
        callback(error);
    }

    /// Leaves the callback installed, as a cpal stream that keeps running does.
    pub(crate) fn trigger_retained(&self, error: CpalError) {
        let mut callback = self.callback.lock().unwrap();
        let callback = callback
            .as_mut()
            .expect("stream error callback should be captured before triggering");
        callback(error);
    }
}

/// Blocks `input_sample_rate` after recording its device selection.
#[derive(Clone, Default)]
pub(crate) struct InputSampleRateGate {
    state: Arc<(Mutex<InputSampleRateGateState>, Condvar)>,
}

impl InputSampleRateGate {
    pub(crate) fn hold(&self) {
        self.state.0.lock().unwrap().released = false;
    }

    pub(crate) fn release(&self) {
        let (state, wake) = &*self.state;
        state.lock().unwrap().released = true;
        wake.notify_all();
    }

    /// Releases the gate and fails the query that waits on it, as a device that
    /// disappears for a moment does. Later queries succeed.
    pub(crate) fn release_failing_one(&self) {
        self.state.0.lock().unwrap().fail_next = true;
        self.release();
    }

    /// Makes the next query panic. The core runs it on the task that needs the rate.
    pub(crate) fn release_panicking_one(&self) {
        self.state.0.lock().unwrap().panic_next = true;
        self.release();
    }

    /// Waits for the release and returns whether this query fails.
    fn wait(&self) -> bool {
        let (state, wake) = &*self.state;
        let mut state = state.lock().unwrap();
        while !state.released {
            state = wake.wait(state).unwrap();
        }
        let panics = std::mem::take(&mut state.panic_next);
        let fails = std::mem::take(&mut state.fail_next);
        // The panic must not poison the gate.
        drop(state);
        assert!(!panics, "the audio driver failed");
        fails
    }
}

#[derive(Default)]
struct InputSampleRateGateState {
    released: bool,
    fail_next: bool,
    panic_next: bool,
}

/// Blocks `open_output` after recording its device selection.
#[derive(Clone, Default)]
pub(crate) struct OutputOpenGate {
    state: Arc<(Mutex<OutputOpenGateState>, Condvar)>,
}

impl OutputOpenGate {
    pub(crate) fn release(&self) {
        let (state, wake) = &*self.state;
        state.lock().unwrap().released = true;
        wake.notify_all();
    }

    /// Blocks, so call it off the async workers (`spawn_blocking`).
    pub(crate) fn wait_until_entered(&self) {
        let (state, wake) = &*self.state;
        let (state, timeout) = wake
            .wait_timeout_while(state.lock().unwrap(), Duration::from_secs(30), |state| {
                !state.entered
            })
            .unwrap();
        assert!(
            state.entered && !timeout.timed_out(),
            "open_output never reached the output gate"
        );
    }

    pub(crate) fn wait(&self) {
        let (state, wake) = &*self.state;
        let mut state = state.lock().unwrap();
        state.entered = true;
        wake.notify_all();
        while !state.released {
            state = wake.wait(state).unwrap();
        }
    }
}

#[derive(Default)]
struct OutputOpenGateState {
    entered: bool,
    released: bool,
}

#[derive(Debug, Clone)]
struct ControlledInput {
    inner: MockAudioInput,
    panic_on_read: Arc<AtomicBool>,
}

impl AudioInput for ControlledInput {
    fn read_into(&mut self, dst: &mut [f32]) -> Result<usize, telepathy_audio::Error> {
        assert!(
            !self.panic_on_read.swap(false, Relaxed),
            "simulated room input task panic"
        );
        self.inner.read_into(dst)
    }
}

#[derive(Clone)]
pub(crate) struct CallbackCapturingAudioHost {
    pub(crate) input_error_probe: StreamErrorProbe,
    pub(crate) output_error_probe: StreamErrorProbe,
    pub(crate) device_selection_probe: DeviceSelectionProbe,
    /// `open_output` fails at once, without capturing the error callback.
    pub(crate) fail_output_synchronously: Arc<AtomicBool>,
    pub(crate) fail_input_synchronously: Arc<AtomicBool>,
    pub(crate) fail_input_immediately: Arc<AtomicBool>,
    pub(crate) panic_input: Arc<AtomicBool>,
    /// The next `open_output` panics.
    pub(crate) panic_output_open: Arc<AtomicBool>,
    /// The microphones that are open.
    pub(crate) open_inputs: Arc<AtomicUsize>,
    input_sample_rate_gate: Option<InputSampleRateGate>,
    input_open_gate: Option<OutputOpenGate>,
    output_open_gate: Option<OutputOpenGate>,
    input_close_gate: Option<OutputOpenGate>,
}

impl CallbackCapturingAudioHost {
    pub(crate) fn new(
        input_error_probe: StreamErrorProbe,
        output_error_probe: StreamErrorProbe,
    ) -> Self {
        Self {
            input_error_probe,
            output_error_probe,
            device_selection_probe: DeviceSelectionProbe::default(),
            fail_output_synchronously: Arc::new(AtomicBool::new(false)),
            fail_input_synchronously: Arc::new(AtomicBool::new(false)),
            fail_input_immediately: Arc::new(AtomicBool::new(false)),
            panic_input: Arc::new(AtomicBool::new(false)),
            panic_output_open: Arc::new(AtomicBool::new(false)),
            open_inputs: Arc::default(),
            input_sample_rate_gate: None,
            input_open_gate: None,
            output_open_gate: None,
            input_close_gate: None,
        }
    }

    pub(crate) fn with_device_selection_probe(mut self, probe: DeviceSelectionProbe) -> Self {
        self.device_selection_probe = probe;
        self
    }

    pub(crate) fn with_input_sample_rate_gate(mut self, gate: InputSampleRateGate) -> Self {
        self.input_sample_rate_gate = Some(gate);
        self
    }

    pub(crate) fn with_input_open_gate(mut self, gate: OutputOpenGate) -> Self {
        self.input_open_gate = Some(gate);
        self
    }

    pub(crate) fn with_output_open_gate(mut self, gate: OutputOpenGate) -> Self {
        self.output_open_gate = Some(gate);
        self
    }

    /// A call closes its streams after the controller has exited and before it releases the
    /// call slot, and waits three seconds for them. This holds that window open for as long.
    pub(crate) fn with_input_close_gate(mut self, gate: OutputOpenGate) -> Self {
        self.input_close_gate = Some(gate);
        self
    }
}

impl AudioHost for CallbackCapturingAudioHost {
    type InputStream = GatedInputStream;
    type OutputStream = ();

    fn list_all_devices(
        &self,
    ) -> Result<telepathy_audio::devices::AudioDeviceList, telepathy_audio::devices::DeviceError>
    {
        Ok(telepathy_audio::devices::AudioDeviceList {
            input_devices: vec![telepathy_audio::devices::AudioDeviceInfo {
                name: "Mock Input".to_string(),
                id: "mock".to_string(),
            }],
            output_devices: vec![telepathy_audio::devices::AudioDeviceInfo {
                name: "Mock Output".to_string(),
                id: "mock".to_string(),
            }],
        })
    }

    fn input_sample_rate(
        &self,
        device_id: Option<&str>,
    ) -> Result<u32, telepathy_audio::devices::DeviceError> {
        self.device_selection_probe
            .record(DeviceSelectionOperation::InputSampleRate, device_id);
        let disappeared = self
            .input_sample_rate_gate
            .as_ref()
            .is_some_and(InputSampleRateGate::wait);
        if disappeared || device_id == Some(STALE_INPUT_DEVICE_ID) {
            return Err(DeviceError::DeviceNotFound {
                direction: DeviceDirection::Input,
                id: STALE_INPUT_DEVICE_ID.to_string(),
            });
        }
        Ok(DEFAULT_SAMPLE_RATE)
    }

    #[cfg(not(target_family = "wasm"))]
    fn open_input(
        &self,
        device_id: Option<&str>,
        error_callback: Option<StreamErrorCallback>,
    ) -> Result<
        (impl AudioInput + Send + 'static, u32, Self::InputStream),
        telepathy_audio::devices::DeviceError,
    > {
        self.device_selection_probe
            .record(DeviceSelectionOperation::OpenInput, device_id);
        if let Some(gate) = &self.input_open_gate {
            gate.wait();
        }
        if self.fail_input_synchronously.load(Relaxed) {
            self.input_error_probe.signal_setup_attempt();
            return Err(telepathy_audio::devices::DeviceError::NoOutputDevice);
        }
        if self.fail_input_immediately.load(Relaxed) {
            let mut callback = error_callback.expect("input error callback should be installed");
            callback(simulated_stream_error("input unavailable during open"));
        } else {
            self.input_error_probe.capture(error_callback);
        }
        self.open_inputs.fetch_add(1, Relaxed);
        Ok((
            ControlledInput {
                inner: MockAudioInput::default(),
                panic_on_read: self.panic_input.clone(),
            },
            DEFAULT_SAMPLE_RATE,
            GatedInputStream {
                close_gate: self.input_close_gate.clone(),
                open: Arc::clone(&self.open_inputs),
            },
        ))
    }

    fn open_output(
        &self,
        device_id: Option<&str>,
        error_callback: Option<StreamErrorCallback>,
    ) -> Result<
        (impl AudioOutput + Send + 'static, u32, Self::OutputStream),
        telepathy_audio::devices::DeviceError,
    > {
        self.device_selection_probe
            .record(DeviceSelectionOperation::OpenOutput, device_id);
        assert!(
            !self.panic_output_open.swap(false, Relaxed),
            "the audio driver failed"
        );
        if let Some(gate) = &self.output_open_gate {
            gate.wait();
        }
        if device_id == Some(STALE_OUTPUT_DEVICE_ID) {
            self.output_error_probe.signal_setup_attempt();
            return Err(DeviceError::DeviceNotFound {
                direction: DeviceDirection::Output,
                id: STALE_OUTPUT_DEVICE_ID.to_string(),
            });
        }
        if self.fail_output_synchronously.load(Relaxed) {
            self.output_error_probe.signal_setup_attempt();
            return Err(telepathy_audio::devices::DeviceError::NoOutputDevice);
        }
        self.output_error_probe.capture(error_callback);
        Ok((MockAudioOutput, DEFAULT_SAMPLE_RATE, ()))
    }
}

pub(crate) struct GatedInputStream {
    close_gate: Option<OutputOpenGate>,
    open: Arc<AtomicUsize>,
}

impl Drop for GatedInputStream {
    fn drop(&mut self) {
        if let Some(gate) = &self.close_gate {
            gate.wait();
        }
        self.open.fetch_sub(1, Relaxed);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeviceSelectionOperation {
    InputSampleRate,
    OpenInput,
    OpenOutput,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct DeviceSelectionProbe {
    attempts: Arc<Mutex<Vec<DeviceSelectionAttempt>>>,
    changed: Arc<Notify>,
}

impl DeviceSelectionProbe {
    fn record(&self, operation: DeviceSelectionOperation, device_id: Option<&str>) {
        self.attempts
            .lock()
            .unwrap()
            .push((operation, device_id.map(str::to_owned)));
        self.changed.notify_one();
    }

    pub(crate) async fn wait_for(
        &self,
        operation: DeviceSelectionOperation,
        device_id: &str,
        expected: usize,
    ) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            if self
                .attempts
                .lock()
                .unwrap()
                .iter()
                .filter(|(attempted, id)| {
                    *attempted == operation && id.as_deref() == Some(device_id)
                })
                .count()
                >= expected
            {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for {operation:?} with device {device_id:?}; attempts={:?}",
                self.snapshot()
            );
            tokio::select! { _ = self.changed.notified() => {}, _ = sleep(Duration::from_millis(100)) => {} }
        }
    }

    pub(crate) fn snapshot(&self) -> Vec<DeviceSelectionAttempt> {
        self.attempts.lock().unwrap().clone()
    }

    pub(crate) fn assert_no_default_attempt(&self, operation: DeviceSelectionOperation) {
        let attempts = self.snapshot();
        assert!(
            !attempts
                .iter()
                .any(|(attempted, id)| *attempted == operation && id.is_none()),
            "{operation:?} must not fall back to the default device; attempts={attempts:?}"
        );
    }
}

pub(crate) fn simulated_stream_error(message: &'static str) -> CpalError {
    CpalError::with_message(CpalErrorKind::DeviceNotAvailable, message)
}

/// Mirrors what cpal's JACK and AAudio hosts send when real-time promotion is
/// refused: the stream keeps running and only this diagnostic is reported.
pub(crate) fn simulated_realtime_denied() -> CpalError {
    CpalError::with_message(
        CpalErrorKind::RealtimeDenied,
        "SCHED_FIFO refused: RLIMIT_RTPRIO is 0 for this process",
    )
}

/// Mirrors what cpal's WASAPI host sends when a capture packet is flagged
/// `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY`. The stream keeps running.
pub(crate) fn simulated_xrun() -> CpalError {
    CpalError::from(CpalErrorKind::Xrun)
}

/// Mirrors what cpal sends on macOS when the default output changes, and on iOS
/// when a headset is unplugged. The stream has moved to the new device.
pub(crate) fn simulated_device_changed() -> CpalError {
    CpalError::with_message(CpalErrorKind::DeviceChanged, "Audio route changed")
}

pub(crate) fn stream_error_scenario<'a>(
    trigger_input: bool,
    input_error_probe: &'a StreamErrorProbe,
    output_error_probe: &'a StreamErrorProbe,
) -> (&'a StreamErrorProbe, &'static str, &'static str) {
    // The simulated driver message must not reach the frontend on either side.
    if trigger_input {
        (
            input_error_probe,
            "Microphone error",
            "simulated input device disconnected",
        )
    } else {
        (
            output_error_probe,
            "Speaker error",
            "simulated output device disconnected",
        )
    }
}
