use crate::signals::{EventLog, Gate};
use iroh::address_lookup::memory::MemoryLookup;
use iroh::tls::CaTlsConfig;
use iroh::{PublicKey, RelayMap, SecretKey};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize};
use std::sync::{Arc, Condvar, Mutex, Once, OnceLock};
use std::thread;
use std::time::Duration;
use telepathy_audio::devices::{AudioHost, DeviceDirection, DeviceError};
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_audio::internal::traits::{AudioInput, AudioOutput};
use telepathy_audio::io::StreamErrorCallback;
use telepathy_audio::{CpalError, CpalErrorKind};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::internal::callbacks::{EventAnswer, EventHandler};
use telepathy_core::overlay::Overlay;
use telepathy_core::types::Contact;
use telepathy_core::types::{
    CallState, CodecConfig, CoreEvent, IncomingCall, ManagerState, NetworkConfig, NetworkSettings,
    ReceivedChat, ScreenshareConfig, SessionStatus, Statistics, VideoLifecycleEvent,
};
use tokio::sync::{Notify, watch};
use tokio::time::{interval, sleep};
use tracing::info;
use tracing_subscriber::EnvFilter;
use uuid::Uuid;

pub(super) static TEST_TRACING_INIT: Once = Once::new();
pub(super) static RELAY_INIT: Once = Once::new();
pub(super) static RELAY_DETAILS: OnceLock<RelayMap> = OnceLock::new();
/// Single shared in-process address lookup. `setup_endpoint` registers each
/// peer's `addr()` here right after bind, so every test client resolves the
/// others from the same map.
pub(super) static SHARED_ADDRESS_LOOKUP: OnceLock<MemoryLookup> = OnceLock::new();

pub(super) const SEQUENCED_STEP: f32 = 1.0 / 4096.0;
pub(super) const DEFAULT_SAMPLE_RATE: u32 = 48_000;
pub(super) const MOCK_DEVICE_ID: &str = "mock";
pub(super) const STALE_INPUT_DEVICE_ID: &str = "stale-input";
pub(super) const STALE_OUTPUT_DEVICE_ID: &str = "stale-output";

pub(super) type RecordingTelepathyHandle<H> = TelepathyHandle<H>;

pub(super) struct ClientHarness<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Behind an `Arc` so the recorder can answer prompts through it.
    pub(super) telepathy: Arc<RecordingTelepathyHandle<H>>,
    pub(super) is_active: Arc<AtomicBool>,
    pub(super) session_status_probe: SessionStatusProbe,
}

impl<H> ClientHarness<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Removes `contact`. Removal retires only that peer: its session and any
    /// call with it end, while the runtime and every other session keep running.
    pub(super) async fn remove_contact(&self, contact: &Contact) {
        self.telepathy.stop_session(contact).await;
    }
}

pub(super) async fn start_ready_manager<H>(
    handle: &mut RecordingTelepathyHandle<H>,
    identity: &SecretKey,
    contacts: &[Contact],
) where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    handle
        .set_identity(&identity.to_bytes(), Vec::new())
        .await
        .expect("configure client identity");
    // Contacts passed with the identity would be dialed at once. The tests
    // decide who dials whom.
    for contact in contacts {
        handle.update_contact(contact);
    }
    handle
        .start_manager_and_wait()
        .await
        .expect("apply initial runtime");
}

/// Builds a harness handle on `callbacks`: starts its manager, then lets the
/// recorder answer the core's prompts through the handle's public `answer_call`.
pub(super) async fn started_handle<H>(
    network_config: &NetworkConfig,
    codec_config: &CodecConfig,
    host: H,
    callbacks: RecordingEvents,
    identity: &SecretKey,
    contacts: &[Contact],
) -> Arc<RecordingTelepathyHandle<H>>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let prompts = callbacks.prompts.clone();
    let mut telepathy: RecordingTelepathyHandle<H> = TelepathyHandle::new(
        host,
        network_config,
        &ScreenshareConfig::default(),
        &Overlay::default(),
        codec_config,
        callbacks.handler(),
    );
    start_ready_manager(&mut telepathy, identity, contacts).await;
    let telepathy = Arc::new(telepathy);
    prompts.bind(&telepathy);
    telepathy
}

#[derive(Clone)]
pub(super) struct SessionStatusProbe {
    statuses: Arc<Mutex<HashMap<Vec<u8>, SessionStatus>>>,
    connected_counts: Arc<Mutex<HashMap<Vec<u8>, usize>>>,
    /// Connecting statuses per peer: each outbound dial reports one before it connects.
    connecting_counts: Arc<Mutex<HashMap<Vec<u8>, usize>>>,
    changed: Arc<Notify>,
    park_connecting: Arc<AtomicBool>,
    connecting_released: watch::Sender<bool>,
}

impl Default for SessionStatusProbe {
    fn default() -> Self {
        let (connecting_released, _) = watch::channel(false);
        Self {
            statuses: Arc::default(),
            connected_counts: Arc::default(),
            connecting_counts: Arc::default(),
            changed: Arc::new(Notify::new()),
            park_connecting: Arc::new(AtomicBool::new(false)),
            connecting_released,
        }
    }
}

impl SessionStatusProbe {
    pub(super) fn connected_count(&self, peer_id: &[u8]) -> usize {
        self.connected_counts
            .lock()
            .unwrap()
            .get(peer_id)
            .copied()
            .unwrap_or_default()
    }

    /// How many outbound dials to `peer_id` have started.
    pub(super) fn connecting_count(&self, peer_id: &[u8]) -> usize {
        self.connecting_counts
            .lock()
            .unwrap()
            .get(peer_id)
            .copied()
            .unwrap_or_default()
    }

    /// Waits up to `within` for at least `expected` Connected statuses for
    /// `peer_id` and returns the count observed. Connected is emitted by the
    /// session's connection monitor on its first one-second tick, so it trails
    /// the session being installed.
    pub(super) async fn wait_for_connected_count(
        &self,
        peer_id: &[u8],
        expected: usize,
        within: Duration,
    ) -> usize {
        let wait = async {
            loop {
                let changed = self.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if self.connected_count(peer_id) >= expected {
                    return;
                }
                changed.await;
            }
        };
        let _ = tokio::time::timeout(within, wait).await;
        self.connected_count(peer_id)
    }

    fn record(&self, peer_id: &[u8], status: SessionStatus) -> bool {
        let is_connecting = matches!(status, SessionStatus::Connecting);
        if is_connecting {
            *self
                .connecting_counts
                .lock()
                .unwrap()
                .entry(peer_id.to_vec())
                .or_default() += 1;
        }
        if matches!(status, SessionStatus::Connected { .. }) {
            *self
                .connected_counts
                .lock()
                .unwrap()
                .entry(peer_id.to_vec())
                .or_default() += 1;
        }
        self.statuses
            .lock()
            .unwrap()
            .insert(peer_id.to_vec(), status);
        self.changed.notify_waiters();
        is_connecting && self.park_connecting.load(Relaxed)
    }

    pub(super) fn park_connecting(&self) {
        self.park_connecting.store(true, Relaxed);
        // `send` drops the value when no receiver exists (the initial receiver
        // is discarded at construction and callbacks subscribe only once they
        // park); `send_replace` stores unconditionally.
        self.connecting_released.send_replace(true);
    }

    pub(super) fn release_connecting(&self) {
        self.park_connecting.store(false, Relaxed);
        self.connecting_released.send_replace(false);
    }

    async fn wait_for_connecting_release(&self) {
        let mut released = self.connecting_released.subscribe();
        loop {
            if !self.park_connecting.load(Relaxed) || !*released.borrow() {
                return;
            }
            if released.changed().await.is_err() {
                return;
            }
        }
    }

    pub(super) async fn wait_for(&self, peer_id: &[u8], expected: SessionStatus) {
        let wait = async {
            loop {
                let changed = self.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if let Some(status) = self.statuses.lock().unwrap().get(peer_id)
                    && std::mem::discriminant(status) == std::mem::discriminant(&expected)
                {
                    return;
                }
                changed.await;
            }
        };
        if tokio::time::timeout(Duration::from_secs(60), wait)
            .await
            .is_err()
        {
            let observed = self.statuses.lock().unwrap().get(peer_id).cloned();
            panic!(
                "timed out waiting for {expected:?} session status for {peer_id:?}, got {observed:?}"
            );
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct SequencedInput {
    counter: Arc<AtomicUsize>,
    sample_rate: u32,
}

impl SequencedInput {
    pub(super) fn new(sample_rate: u32) -> Self {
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
pub(super) struct RecordingOutput {
    log: Arc<Mutex<Vec<usize>>>,
    written: Arc<Notify>,
}

impl RecordingOutput {
    pub(super) async fn wait_for_frames(&self, count: usize) {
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

    pub(super) fn frames(&self) -> Vec<usize> {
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
pub(super) struct StreamErrorProbe {
    callback: Arc<Mutex<Option<StreamErrorCallback>>>,
    ready: Arc<Notify>,
}

/// Blocks `input_sample_rate` after recording its device selection. Tests use
/// this to close the control stream before a setup failure resumes.
#[derive(Clone, Default)]
pub(super) struct InputSampleRateGate {
    state: Arc<(Mutex<InputSampleRateGateState>, Condvar)>,
}

#[derive(Default)]
struct InputSampleRateGateState {
    released: bool,
    fail_next: bool,
}

impl InputSampleRateGate {
    /// Holds the queries from now on, after an earlier release.
    pub(super) fn hold(&self) {
        self.state.0.lock().unwrap().released = false;
    }

    pub(super) fn release(&self) {
        let (state, wake) = &*self.state;
        state.lock().unwrap().released = true;
        wake.notify_all();
    }

    /// Releases the gate and fails the query that waits on it, as a device that
    /// disappears for a moment does. Later queries succeed.
    pub(super) fn release_failing_one(&self) {
        self.state.0.lock().unwrap().fail_next = true;
        self.release();
    }

    /// Waits for the release and returns whether this query fails.
    fn wait(&self) -> bool {
        let (state, wake) = &*self.state;
        let mut state = state.lock().unwrap();
        while !state.released {
            state = wake.wait(state).unwrap();
        }
        std::mem::take(&mut state.fail_next)
    }
}

/// Blocks `open_output` after recording its device selection. Tests use this
/// to gate the production `setup_output` path through the host instead of
/// locking `AudioControls::output_device`, which is `pub(crate)`.
#[derive(Clone, Default)]
pub(super) struct OutputOpenGate {
    state: Arc<(Mutex<OutputOpenGateState>, Condvar)>,
}

#[derive(Default)]
struct OutputOpenGateState {
    entered: bool,
    released: bool,
}

impl OutputOpenGate {
    pub(super) fn release(&self) {
        let (state, wake) = &*self.state;
        state.lock().unwrap().released = true;
        wake.notify_all();
    }

    /// Blocks the calling thread until `open_output` is parked on the gate.
    ///
    /// Call this off the async workers (`spawn_blocking`). The parked
    /// `open_output` holds a runtime worker, and a task woken from inside that
    /// poll lands in the worker's LIFO slot, which other workers cannot steal,
    /// so an async waiter there would never run to release the gate.
    pub(super) fn wait_until_entered(&self) {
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

    /// Parks the calling thread on the gate until it is released.
    pub(super) fn wait(&self) {
        let (state, wake) = &*self.state;
        let mut state = state.lock().unwrap();
        state.entered = true;
        wake.notify_all();
        while !state.released {
            state = wake.wait(state).unwrap();
        }
    }
}

impl StreamErrorProbe {
    pub(super) fn new() -> Self {
        Self {
            callback: Arc::new(Mutex::new(None)),
            ready: Arc::new(Notify::new()),
        }
    }

    pub(super) fn capture(&self, callback: Option<StreamErrorCallback>) {
        *self.callback.lock().unwrap() = callback;
        self.ready.notify_one();
    }

    pub(super) async fn wait_captured(&self) {
        self.ready.notified().await;
    }

    /// Whether a stream has installed its error callback, that is, was opened.
    pub(super) fn captured(&self) -> bool {
        self.callback.lock().unwrap().is_some()
    }

    pub(super) fn signal_setup_attempt(&self) {
        self.ready.notify_one();
    }

    pub(super) async fn wait_setup_attempted(&self) {
        self.ready.notified().await;
    }

    pub(super) fn trigger(&self, error: CpalError) {
        let mut callback = self
            .callback
            .lock()
            .unwrap()
            .take()
            .expect("stream error callback should be captured before triggering");
        callback(error);
    }

    /// Delivers `error` while leaving the callback installed, matching a cpal
    /// stream that keeps running and may report later errors.
    pub(super) fn trigger_retained(&self, error: CpalError) {
        let mut callback = self.callback.lock().unwrap();
        let callback = callback
            .as_mut()
            .expect("stream error callback should be captured before triggering");
        callback(error);
    }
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
pub(super) struct CallbackCapturingAudioHost {
    pub(super) input_error_probe: StreamErrorProbe,
    pub(super) output_error_probe: StreamErrorProbe,
    pub(super) device_selection_probe: DeviceSelectionProbe,
    /// When set, `open_output` returns a synchronous `DeviceError`
    /// (simulating an exclusively-held output device) without capturing
    /// the stream error callback.
    pub(super) fail_output_synchronously: Arc<AtomicBool>,
    pub(super) fail_input_synchronously: Arc<AtomicBool>,
    pub(super) fail_input_immediately: Arc<AtomicBool>,
    pub(super) panic_input: Arc<AtomicBool>,
    input_sample_rate_gate: Option<InputSampleRateGate>,
    output_open_gate: Option<OutputOpenGate>,
    input_close_gate: Option<OutputOpenGate>,
}

impl CallbackCapturingAudioHost {
    pub(super) fn new(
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
            input_sample_rate_gate: None,
            output_open_gate: None,
            input_close_gate: None,
        }
    }

    pub(super) fn with_device_selection_probe(mut self, probe: DeviceSelectionProbe) -> Self {
        self.device_selection_probe = probe;
        self
    }

    pub(super) fn with_input_sample_rate_gate(mut self, gate: InputSampleRateGate) -> Self {
        self.input_sample_rate_gate = Some(gate);
        self
    }

    pub(super) fn with_output_open_gate(mut self, gate: OutputOpenGate) -> Self {
        self.output_open_gate = Some(gate);
        self
    }

    /// Blocks every input stream close on `gate` until it is released, as a
    /// platform device whose close is slow does. A call drops its streams in
    /// teardown after the controller has exited and before it releases the call
    /// slot, so this holds that window open.
    pub(super) fn with_input_close_gate(mut self, gate: OutputOpenGate) -> Self {
        self.input_close_gate = Some(gate);
        self
    }
}

/// The input stream of a `CallbackCapturingAudioHost`. Dropping it closes the
/// device, which waits on the close gate when one is set.
pub(super) struct GatedInputStream {
    close_gate: Option<OutputOpenGate>,
}

impl Drop for GatedInputStream {
    fn drop(&mut self) {
        if let Some(gate) = &self.close_gate {
            gate.wait();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DeviceSelectionOperation {
    InputSampleRate,
    OpenInput,
    OpenOutput,
}

type DeviceSelectionAttempt = (DeviceSelectionOperation, Option<String>);

#[derive(Debug, Clone, Default)]
pub(super) struct DeviceSelectionProbe {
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

    pub(super) async fn wait_for(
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

    pub(super) fn snapshot(&self) -> Vec<DeviceSelectionAttempt> {
        self.attempts.lock().unwrap().clone()
    }

    pub(super) fn assert_no_default_attempt(&self, operation: DeviceSelectionOperation) {
        let attempts = self.snapshot();
        assert!(
            !attempts
                .iter()
                .any(|(attempted, id)| *attempted == operation && id.is_none()),
            "{operation:?} must not fall back to the default device; attempts={attempts:?}"
        );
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
        Ok((
            ControlledInput {
                inner: MockAudioInput::default(),
                panic_on_read: self.panic_input.clone(),
            },
            DEFAULT_SAMPLE_RATE,
            GatedInputStream {
                close_gate: self.input_close_gate.clone(),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RoomEventKind {
    Join,
    Leave,
}

#[derive(Clone, Default)]
pub(super) struct PendingAcceptProbe {
    pub(super) opened: Arc<AtomicUsize>,
    pub(super) cancelled: Arc<AtomicUsize>,
    pub(super) accepted: Arc<AtomicUsize>,
    pub(super) opened_notify: Arc<Notify>,
    pub(super) cancelled_notify: Arc<Notify>,
    pub(super) accepted_notify: Arc<Notify>,
    /// The prompt the core opened last.
    pub(super) latest: Arc<AtomicU32>,
    /// Answers requested before any prompt was open; the next prompt takes one.
    deferred: Arc<AtomicUsize>,
    answers: PromptAnswers,
}

/// Answers the core's accept prompts for a test, through the handle's public
/// `answer_call` once the handle exists.
#[derive(Clone, Default)]
pub(super) struct PromptAnswers(Arc<Mutex<Option<Answerer>>>);

type Answerer = Box<dyn Fn(u32, bool) -> bool + Send + Sync>;

impl PromptAnswers {
    /// Lets the answers reach `handle`. Call once the handle exists; until then
    /// every answer is refused.
    pub(super) fn bind<H>(&self, handle: &Arc<RecordingTelepathyHandle<H>>)
    where
        H: AudioHost + Send + Sync + Clone + 'static,
    {
        let handle = Arc::downgrade(handle);
        *self.0.lock().unwrap() = Some(Box::new(move |prompt_id, accept| {
            handle
                .upgrade()
                .is_some_and(|handle| handle.answer_call(prompt_id, accept))
        }));
    }

    fn answer(&self, prompt_id: u32, accept: bool) -> bool {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|answer| answer(prompt_id, accept))
    }
}

/// How many manager lifecycle cycles the recorder holds `manager_state` to.
/// `Single` pins to one activation; `RevisionCycles` pins manager retries caused
/// by desired-runtime revision changes; `Restartable` accepts any number so
/// `restart_manager()` tests are not held to an exact count.
#[derive(Debug, Clone, Default)]
pub(super) enum ManagerLifecycle {
    #[default]
    Single,
    RevisionCycles(usize),
    Restartable,
    StartingGate(Gate),
    ActiveGate(Gate),
}

impl PendingAcceptProbe {
    pub(super) async fn wait_opened(&self) {
        wait_for_counter(&self.opened, &self.opened_notify, 1, "accept prompt opened").await;
    }

    pub(super) async fn wait_opened_count(&self, expected: usize) {
        wait_for_counter(
            &self.opened,
            &self.opened_notify,
            expected,
            "accept prompt opened",
        )
        .await;
    }

    pub(super) async fn wait_cancelled(&self) {
        wait_for_counter(
            &self.cancelled,
            &self.cancelled_notify,
            1,
            "accept prompt cancelled",
        )
        .await;
    }

    pub(super) async fn wait_cancelled_count(&self, expected: usize) {
        wait_for_counter(
            &self.cancelled,
            &self.cancelled_notify,
            expected,
            "accept prompt cancelled",
        )
        .await;
    }

    /// The core showed a prompt. An accept requested before any prompt was
    /// open applies to it.
    fn opened(&self, prompt_id: u32) {
        self.latest.store(prompt_id, Relaxed);
        let deferred = self
            .deferred
            .try_update(Relaxed, Relaxed, |waiting| waiting.checked_sub(1));
        if deferred.is_ok() {
            self.answered(prompt_id, true);
        }
        self.opened.fetch_add(1, Relaxed);
        self.opened_notify.notify_waiters();
    }

    /// The core closed a prompt the user had not answered.
    fn closed(&self, prompt_id: u32) {
        if self.latest.load(Relaxed) == prompt_id {
            self.cancelled.fetch_add(1, Relaxed);
            self.cancelled_notify.notify_waiters();
        }
    }

    fn answered(&self, prompt_id: u32, accept: bool) -> bool {
        if !self.answers.answer(prompt_id, accept) {
            return false;
        }
        self.accepted.fetch_add(1, Relaxed);
        self.accepted_notify.notify_waiters();
        true
    }

    /// Resolves the current prompt as accepted. An accept requested before any
    /// prompt was open applies to the next one, so calling this before
    /// `wait_opened` is safe.
    pub(super) fn accept(&self) {
        if !self.answered(self.latest.load(Relaxed), true) {
            self.deferred.fetch_add(1, Relaxed);
        }
    }

    pub(super) async fn wait_accepted(&self) {
        wait_for_counter(
            &self.accepted,
            &self.accepted_notify,
            1,
            "accept prompt accepted",
        )
        .await;
    }
}

static LOG_CAPTURE: std::sync::OnceLock<Arc<Mutex<Vec<String>>>> = std::sync::OnceLock::new();

fn log_capture() -> &'static Arc<Mutex<Vec<String>>> {
    LOG_CAPTURE.get_or_init(|| Arc::new(Mutex::new(Vec::new())))
}

/// Tee writer: forwards formatted log lines to stdout and captures them for
/// assertions on emitted events (e.g. race paths that produce no callback).
struct LogTeeWriter;

impl std::io::Write for LogTeeWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let text = String::from_utf8_lossy(buf);
        {
            let mut capture = log_capture().lock().unwrap();
            for line in text.lines() {
                capture.push(line.to_string());
            }
        }
        std::io::stdout().write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::io::stdout().flush()
    }
}

struct LogTeeMakeWriter;

impl tracing_subscriber::fmt::MakeWriter<'_> for LogTeeMakeWriter {
    type Writer = LogTeeWriter;

    fn make_writer(&self) -> Self::Writer {
        LogTeeWriter
    }
}

pub(super) fn log_lines_containing(markers: &[&str]) -> Vec<String> {
    log_capture()
        .lock()
        .unwrap()
        .iter()
        .filter(|line| markers.iter().all(|marker| line.contains(marker)))
        .cloned()
        .collect()
}

pub(super) async fn wait_for_log_line(markers: &[&str], label: &str) {
    wait_for_log_line_count(markers, 1, label).await;
}

pub(super) async fn wait_for_log_line_count(markers: &[&str], minimum: usize, label: &str) {
    let mut poll = interval(Duration::from_millis(25));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        poll.tick().await;
        if log_lines_containing(markers).len() >= minimum {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {minimum} log lines containing {markers:?} ({label})"
        );
    }
}

pub(super) fn init_test_tracing() {
    TEST_TRACING_INIT.call_once(|| {
        let _ = tracing_subscriber::fmt()
            .with_writer(LogTeeMakeWriter)
            .with_ansi(false)
            .with_env_filter(
                EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| EnvFilter::new("telepathy_core=info")),
            )
            .try_init();
    });
}

/// How long a test waits for the manager to set up or tear down an endpoint before
/// it reports a hang. Setting one up lists the host's network interfaces, which took
/// 11 s on a host where other tests were creating and removing network namespaces.
/// The manager itself waits 30 s for readiness.
pub(super) const MANAGER_BOUND: Duration = Duration::from_secs(30);

pub(super) fn shared_relay_map() -> &'static RelayMap {
    RELAY_INIT.call_once(|| {
        // Initialise the shared address lookup eagerly so subsequent
        // `shared_address_lookup` calls see a populated `MemoryLookup`.
        SHARED_ADDRESS_LOOKUP.get_or_init(MemoryLookup::new);
        tokio::spawn(async move {
            let server = iroh::test_utils::run_relay_server().await.unwrap();
            RELAY_DETAILS.get_or_init(|| server.0);
            sleep(Duration::from_secs(u64::MAX)).await;
        });
    });

    RELAY_DETAILS.wait()
}

/// Returns the test-binary-wide `MemoryLookup`. Initialised via `shared_relay_map`
/// (called below to guarantee ordering) and reused by every subsequent call.
pub(super) fn shared_address_lookup() -> &'static MemoryLookup {
    let _ = shared_relay_map();
    SHARED_ADDRESS_LOOKUP
        .get()
        .expect("shared_address_lookup called before shared_relay_map initialisation")
}

/// Network configuration shared by every in-process peer: the given relay map, the
/// shared address lookup, and no DNS / PKARR discovery. Built through
/// [`NetworkConfig::new`] like any production configuration, with the relay map passed
/// as-is because it carries the relay's OS-assigned QUIC port. The test relay presents
/// a self-signed certificate, so verification is turned off for it.
pub(super) fn in_process_network_config(listen_port: u16, relay_map: &RelayMap) -> NetworkConfig {
    let config = NetworkConfig::new(NetworkSettings {
        listen_port,
        ..NetworkSettings::default()
    })
    .expect("in-process network configuration is valid");
    config.set_relay_map(Some(relay_map.clone()));
    config.set_address_lookup(Some(shared_address_lookup().clone()));
    config.set_tls_config(Some(CaTlsConfig::insecure_skip_verify()));
    config
}

pub(super) async fn build_client<H>(
    relay_map: &RelayMap,
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    host: H,
    call_states: Arc<Mutex<Vec<CallState>>>,
) -> ClientHarness<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    build_client_with(
        relay_map,
        identity,
        contacts,
        codec_config,
        host,
        call_states,
        CallbackSpec::default(),
    )
    .await
}

pub(super) async fn build_client_with_accept_probe<H>(
    relay_map: &RelayMap,
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    host: H,
    call_states: Arc<Mutex<Vec<CallState>>>,
    accept_probe: PendingAcceptProbe,
) -> ClientHarness<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    build_client_with(
        relay_map,
        identity,
        contacts,
        codec_config,
        host,
        call_states,
        CallbackSpec {
            accept_probe: Some(accept_probe),
            ..Default::default()
        },
    )
    .await
}

/// What a client's frontend does differently from one that answers every event at
/// once, accepts every call and sees one manager lifetime.
#[derive(Default)]
pub(super) struct CallbackSpec {
    pub(super) accept_probe: Option<PendingAcceptProbe>,
    pub(super) fail_prompts: bool,
    pub(super) lifecycle: ManagerLifecycle,
    /// These hold the frontend's answer to the call state they are named for.
    pub(super) waiting_gate: Option<Gate>,
    pub(super) connected_gate: Option<Gate>,
    pub(super) call_ended_gate: Option<Gate>,
    pub(super) call_events: EventLog<(u32, CallState)>,
    /// Takes the place of what `lifecycle` does with a manager state.
    pub(super) manager_state: Option<Observe<ManagerState>>,
    pub(super) message_received: Option<Observe<ReceivedChat>>,
    pub(super) statistics: Option<Observe<Statistics>>,
}

/// Builds a client whose frontend follows `spec` and starts its manager.
pub(super) async fn build_client_with<H>(
    relay_map: &RelayMap,
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    host: H,
    call_states: Arc<Mutex<Vec<CallState>>>,
    spec: CallbackSpec,
) -> ClientHarness<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let is_active = Arc::new(AtomicBool::new(false));
    let session_status_probe = SessionStatusProbe::default();
    let callbacks = recording_callbacks(
        spec,
        is_active.clone(),
        call_states,
        session_status_probe.clone(),
    );
    let telepathy = started_handle(
        &in_process_network_config(0, relay_map),
        codec_config,
        host,
        callbacks,
        &identity,
        &contacts,
    )
    .await;

    ClientHarness {
        telepathy,
        is_active,
        session_status_probe,
    }
}

/// A handle whose manager the test starts itself.
pub(super) fn unstarted_handle(
    network_config: &NetworkConfig,
    spec: CallbackSpec,
    session_status_probe: SessionStatusProbe,
) -> RecordingTelepathyHandle<MockAudioHost<MockAudioInput, MockAudioOutput>> {
    let callbacks = recording_callbacks(spec, Arc::default(), Arc::default(), session_status_probe);
    TelepathyHandle::new(
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        network_config,
        &ScreenshareConfig::default(),
        &Overlay::default(),
        &CodecConfig::new(true, true, 5.0),
        callbacks.handler(),
    )
}

/// Future returned by a [`RecordingEvents`] observation hook.
pub(super) type Observed = Pin<Box<dyn Future<Output = ()> + Send>>;
/// Hook invoked when the core reports `A`.
pub(super) type Observe<A> = Arc<dyn Fn(A) -> Observed + Send + Sync>;

pub(super) fn observe<A>(hook: impl Fn(A) -> Observed + Send + Sync + 'static) -> Observe<A> {
    Arc::new(hook)
}

/// Hand-written event handler for the integration tests.
///
/// The core reports through one event handler, so a recording one is the
/// tests' observation point. It lives here instead of as an `#[automock]`-generated
/// mock in `src/`, which keeps test scaffolding out of the production crate.
/// Every hook is optional: an unset observation completes at once, and prompts
/// are accepted.
///
/// Deliberately not `Clone`: the exact-lifecycle check runs when the recorder is
/// dropped, so exactly one instance must exist, owned by the handle under test.
#[derive(Default)]
pub(super) struct RecordingEvents {
    pub(super) session_status: Option<Observe<(SessionStatus, PublicKey)>>,
    pub(super) manager_state: Option<Observe<ManagerState>>,
    pub(super) call_state: Option<Observe<CallState>>,
    /// Every call state with the id of the call it names, in the order they were reported.
    pub(super) call_events: EventLog<(u32, CallState)>,
    pub(super) video_lifecycle: Option<Observe<VideoLifecycleEvent>>,
    pub(super) message_received: Option<Observe<ReceivedChat>>,
    /// Where a recorder without an `incoming_call` hook accepts its prompts,
    /// and where the hook's probe answers them.
    pub(super) prompts: PromptAnswers,
    /// The frontend fails to show every prompt, as one that cannot open its
    /// dialog does.
    pub(super) fail_prompts: bool,
    pub(super) incoming_call: Option<Observe<IncomingCall>>,
    pub(super) incoming_call_closed: Option<Observe<u32>>,
    pub(super) statistics: Option<Observe<Statistics>>,
    /// Exactly-`cycles` bookkeeping for [`ManagerLifecycle::Single`] and
    /// [`ManagerLifecycle::RevisionCycles`], verified on drop.
    pub(super) exact_lifecycle: Option<ExactManagerLifecycle>,
}

impl RecordingEvents {
    /// The core's handler for this recorder, which the handler then owns.
    pub(super) fn handler(self) -> EventHandler {
        Arc::new(move |event| self.on_event(event))
    }

    fn on_event(&self, event: CoreEvent) -> EventAnswer {
        match event {
            CoreEvent::Manager(state) => {
                if let Some(exact) = &self.exact_lifecycle {
                    exact.observe(&state);
                }
                let observe = self.manager_state.clone();
                Box::pin(async move {
                    if let Some(observe) = &observe {
                        observe(state).await;
                    }
                    Ok(())
                })
            }
            CoreEvent::Call { call_id, state } => {
                self.call_events.record((call_id, state.clone()));
                self.observed(self.call_state.clone(), state)
            }
            CoreEvent::Session { peer_id, status } => {
                let peer = PublicKey::from_str(&peer_id).expect("the core names a peer");
                self.observed(self.session_status.clone(), (status, peer))
            }
            CoreEvent::Chat(message) => self.observed(self.message_received.clone(), message),
            CoreEvent::Video(event) => self.observed(self.video_lifecycle.clone(), event),
            CoreEvent::Statistics(stats) => self.observed(self.statistics.clone(), stats),
            CoreEvent::IncomingCallClosed { prompt_id } => {
                self.observed(self.incoming_call_closed.clone(), prompt_id)
            }
            CoreEvent::IncomingCall(call) => {
                if self.fail_prompts {
                    return Box::pin(async { Err("the accept prompt could not be shown".into()) });
                }
                if let Some(observe) = self.incoming_call.clone() {
                    // The hook's probe decides when and how the prompt is answered.
                    Box::pin(async move {
                        observe(call).await;
                        Ok(())
                    })
                } else {
                    self.prompts.answer(call.prompt_id, true);
                    Box::pin(async { Ok(()) })
                }
            }
        }
    }

    /// Runs `observe` on `value` when set, then answers.
    fn observed<A: Send + 'static>(&self, observe: Option<Observe<A>>, value: A) -> EventAnswer {
        Box::pin(async move {
            if let Some(observe) = observe {
                observe(value).await;
            }
            Ok(())
        })
    }
}

/// Exactly `cycles` observations each of `Starting`, `Active`, and `Stopped`: the
/// shape of a manager's lifetime under [`ManagerLifecycle::Single`] and
/// [`ManagerLifecycle::RevisionCycles`]. A surplus fails at the observation, inside
/// the callback, where the core's task boundary may absorb the panic (a manager that
/// restarts under `Single` is therefore tolerated, as it was before); a shortfall
/// fails when the owning recorder is dropped (unless the thread is already panicking).
/// `Failed` is never part of an exact lifecycle and fails at the observation.
pub(super) struct ExactManagerLifecycle {
    cycles: usize,
    counts: [AtomicUsize; 3],
}

impl ExactManagerLifecycle {
    fn new(cycles: usize) -> Self {
        Self {
            cycles,
            counts: [
                AtomicUsize::new(0),
                AtomicUsize::new(0),
                AtomicUsize::new(0),
            ],
        }
    }

    fn observe(&self, state: &ManagerState) {
        let (name, count) = match state {
            ManagerState::Starting => ("Starting", &self.counts[0]),
            ManagerState::Active => ("Active", &self.counts[1]),
            ManagerState::Stopped => ("Stopped", &self.counts[2]),
            ManagerState::Failed => {
                panic!("ManagerState::Failed is not part of an exact manager lifecycle")
            }
        };
        let seen = count.fetch_add(1, Relaxed) + 1;
        assert!(
            seen <= self.cycles,
            "ManagerState::{name} observed {seen} times, expected exactly {}",
            self.cycles
        );
    }

    fn verify(&self) {
        for (name, count) in [
            ("Starting", &self.counts[0]),
            ("Active", &self.counts[1]),
            ("Stopped", &self.counts[2]),
        ] {
            let seen = count.load(Relaxed);
            assert!(
                seen >= self.cycles,
                "ManagerState::{name} observed {seen} times, expected at least {}",
                self.cycles
            );
        }
    }
}

impl Drop for RecordingEvents {
    fn drop(&mut self) {
        if !thread::panicking()
            && let Some(exact) = &self.exact_lifecycle
        {
            exact.verify();
        }
    }
}

/// The recorder for `spec`. It adds each call state to `call_states` once the
/// frontend has answered it.
fn recording_callbacks(
    spec: CallbackSpec,
    is_active: Arc<AtomicBool>,
    call_states: Arc<Mutex<Vec<CallState>>>,
    session_status_probe: SessionStatusProbe,
) -> RecordingEvents {
    let CallbackSpec {
        accept_probe,
        fail_prompts,
        lifecycle,
        waiting_gate,
        connected_gate,
        call_ended_gate,
        call_events,
        manager_state,
        message_received,
        statistics,
    } = spec;
    let session_status: Observe<(SessionStatus, PublicKey)> =
        observe(move |(status, peer): (SessionStatus, PublicKey)| {
            info!("session status got called {status:?} {peer}");
            let park_connecting = session_status_probe.record(peer.as_bytes(), status.clone());
            let session_status_probe = session_status_probe.clone();
            let is_active = is_active.clone();
            Box::pin(async move {
                if park_connecting {
                    session_status_probe.wait_for_connecting_release().await;
                }
                match status {
                    SessionStatus::Connected { .. } => is_active.store(true, Relaxed),
                    SessionStatus::Inactive => is_active.store(false, Relaxed),
                    SessionStatus::Connecting | SessionStatus::Unknown => {}
                }
            })
        });

    let (exact_lifecycle, lifecycle_gate): (
        Option<ExactManagerLifecycle>,
        Option<Observe<ManagerState>>,
    ) = match lifecycle {
        ManagerLifecycle::Single => (Some(ExactManagerLifecycle::new(1)), None),
        ManagerLifecycle::RevisionCycles(cycles) => {
            (Some(ExactManagerLifecycle::new(cycles)), None)
        }
        ManagerLifecycle::Restartable => (None, None),
        ManagerLifecycle::StartingGate(gate) => (
            None,
            Some(observe(move |state| {
                let gate = gate.clone();
                Box::pin(async move {
                    if matches!(state, ManagerState::Starting) {
                        gate.pass().await;
                    }
                })
            })),
        ),
        ManagerLifecycle::ActiveGate(gate) => (
            None,
            Some(observe(move |state| {
                let gate = gate.clone();
                Box::pin(async move {
                    if matches!(state, ManagerState::Active) {
                        gate.pass().await;
                    }
                })
            })),
        ),
    };

    let call_state: Observe<CallState> = observe(move |state| {
        info!("got call state: {state:?}");
        let call_states = call_states.clone();
        let gate = match state {
            CallState::Waiting => waiting_gate.clone(),
            CallState::Connected => connected_gate.clone(),
            CallState::CallEnded(..) => call_ended_gate.clone(),
            CallState::RoomJoin(_) | CallState::RoomLeave(_) => None,
        };
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.pass().await;
            }
            call_states.lock().unwrap().push(state);
        })
    });

    // The probe answers through the recorder's `PromptAnswers`, which the
    // harness binds to the handle once that exists.
    let prompts = accept_probe
        .as_ref()
        .map(|probe| probe.answers.clone())
        .unwrap_or_default();
    let incoming_call = accept_probe.as_ref().map(|probe| {
        let probe = probe.clone();
        observe(move |call: IncomingCall| {
            info!("accept prompt {} opened", call.prompt_id);
            probe.opened(call.prompt_id);
            Box::pin(async {})
        })
    });
    let incoming_call_closed = accept_probe.as_ref().map(|probe| {
        let probe = probe.clone();
        observe(move |prompt_id: u32| {
            info!("accept prompt {prompt_id} closed");
            probe.closed(prompt_id);
            Box::pin(async {})
        })
    });

    RecordingEvents {
        session_status: Some(session_status),
        manager_state: manager_state.or(lifecycle_gate),
        call_state: Some(call_state),
        call_events,
        video_lifecycle: None,
        message_received,
        prompts,
        fail_prompts,
        incoming_call,
        incoming_call_closed,
        statistics,
        exact_lifecycle,
    }
}

pub(super) fn room_join_count(states: &[CallState], peer: &str) -> usize {
    states
        .iter()
        .filter(|state| matches!(state, CallState::RoomJoin(id) if id == peer))
        .count()
}

pub(super) fn room_leave_count(states: &[CallState], peer: &str) -> usize {
    states
        .iter()
        .filter(|state| matches!(state, CallState::RoomLeave(id) if id == peer))
        .count()
}

pub(super) async fn wait_for_room_join_count(
    call_states: &Arc<Mutex<Vec<CallState>>>,
    peer: &str,
    expected: usize,
) {
    let mut poll = interval(Duration::from_millis(100));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        poll.tick().await;
        let count = room_join_count(&call_states.lock().unwrap(), peer);
        if count >= expected {
            info!("observed {count} RoomJoin events for {peer}");
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {expected} RoomJoin events for {peer}, got {count}"
        );
    }
}

pub(super) fn sorted_room_members(a: &Contact, b: &Contact) -> Vec<String> {
    let mut members = vec![a.get_peer_id().to_string(), b.get_peer_id().to_string()];
    members.sort();
    members
}

pub(super) fn call_state_snapshot(call_states: &Arc<Mutex<Vec<CallState>>>) -> Vec<CallState> {
    call_states.lock().unwrap().clone()
}

pub(super) fn simulated_stream_error(message: &'static str) -> CpalError {
    CpalError::with_message(CpalErrorKind::DeviceNotAvailable, message)
}

/// Mirrors what cpal's JACK and AAudio hosts send when real-time promotion is
/// refused: the stream keeps running and only this diagnostic is reported.
pub(super) fn simulated_realtime_denied() -> CpalError {
    CpalError::with_message(
        CpalErrorKind::RealtimeDenied,
        "SCHED_FIFO refused: RLIMIT_RTPRIO is 0 for this process",
    )
}

/// Mirrors what cpal's WASAPI host sends when a capture packet is flagged
/// `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY`: a bare `Xrun` with no message,
/// rendered as "A buffer underrun or overrun occurred.", while the stream keeps
/// running.
pub(super) fn simulated_xrun() -> CpalError {
    CpalError::from(CpalErrorKind::Xrun)
}

pub(super) fn stream_error_scenario<'a>(
    trigger_input: bool,
    input_error_probe: &'a StreamErrorProbe,
    output_error_probe: &'a StreamErrorProbe,
) -> (&'a StreamErrorProbe, &'static str, &'static str) {
    // Local `CallEnded` copy is direction-specific (input -> "Microphone error",
    // output -> "Speaker error" via `CallEndMessage::from_stream_error`). Remote
    // wire reason stays generic (`GoodbyeReason::AudioDeviceError` ->
    // "Audio device error" via `from_goodbye_reason`). Raw cpal/driver wording
    // must NOT reach the frontend on either side.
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

pub(super) fn assert_call_slot_idle<H>(client: &ClientHarness<H>, message: &str)
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let snapshot = client.telepathy.call_slot().snapshot();
    assert_eq!(snapshot.state, CallSlotState::Idle, "{message}");
}

pub(super) async fn wait_for_call_ended_contains(
    call_states: &Arc<Mutex<Vec<CallState>>>,
    expected_message: &str,
    expected_remote: bool,
    label: &str,
) {
    let mut poll = interval(Duration::from_millis(100));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        poll.tick().await;
        let states = call_state_snapshot(call_states);
        if states.iter().any(|state| {
            matches!(
                state,
                CallState::CallEnded(message, remote)
                    if *remote == expected_remote && message.contains(expected_message)
            )
        }) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {label} CallEnded containing '{expected_message}' with remote={expected_remote}; states were {states:?}"
        );
    }
}

pub(super) fn assert_no_call_ended_contains(
    call_states: &Arc<Mutex<Vec<CallState>>>,
    unexpected_message: &str,
    label: &str,
) {
    let states = call_state_snapshot(call_states);
    assert!(
        !states.iter().any(|state| {
            matches!(
                state,
                CallState::CallEnded(message, _) if message.contains(unexpected_message)
            )
        }),
        "{label} should not observe raw stream error text '{unexpected_message}'; states were {states:?}"
    );
}

pub(super) async fn wait_for_counter(
    counter: &AtomicUsize,
    notify: &Notify,
    expected: usize,
    label: &str,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        if counter.load(Relaxed) >= expected {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {label} count to reach {expected}, got {}",
            counter.load(Relaxed)
        );
        tokio::select! {
            _ = notify.notified() => {}
            _ = sleep(Duration::from_millis(100)) => {}
        }
    }
}

pub(super) async fn wait_for_connected(call_states: &Arc<Mutex<Vec<CallState>>>, label: &str) {
    let mut poll = interval(Duration::from_millis(100));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        poll.tick().await;
        let states = call_state_snapshot(call_states);
        if states
            .iter()
            .any(|state| matches!(state, CallState::Connected))
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {label} call state to connect; states were {states:?}"
        );
    }
}

/// Wait until the underlying transport is actually live on the given client.
/// `ClientHarness::is_active` is flipped to `true` on the first
/// `SessionStatus::Connected` callback, so this confirms the QUIC/relay path is
/// warm and not still doing first-packet setup.
pub(super) async fn wait_for_active_transport<H>(client: &ClientHarness<H>, label: &str)
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let mut poll = interval(Duration::from_millis(100));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        poll.tick().await;
        if client.is_active.load(Relaxed) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {label} transport to become active; \
             is_active stayed false for 60s"
        );
    }
}

pub(super) fn assert_no_busy_end(states: &[CallState], label: &str) {
    assert!(
        !states.iter().any(|state| matches!(
            state,
            CallState::CallEnded(reason, true) if reason == "A call is already active"
        )),
        "{label} observed busy call end: {states:?}"
    );
}

pub(super) fn assert_no_call_ended_before_connected(states: &[CallState], label: &str) {
    let connected_index = states
        .iter()
        .position(|state| matches!(state, CallState::Connected))
        .unwrap_or_else(|| panic!("{label} never connected: {states:?}"));
    assert!(
        !states[..connected_index]
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(_, _))),
        "{label} observed CallEnded before Connected: {states:?}"
    );
}

pub(super) fn room_event_sequence(states: &[CallState], peer: &str) -> Vec<RoomEventKind> {
    states
        .iter()
        .filter_map(|state| match state {
            CallState::RoomJoin(id) if id == peer => Some(RoomEventKind::Join),
            CallState::RoomLeave(id) if id == peer => Some(RoomEventKind::Leave),
            _ => None,
        })
        .collect()
}

pub(super) fn assert_room_event_sequence(
    states: &[CallState],
    peer: &str,
    expected: impl AsRef<[RoomEventKind]>,
) {
    let actual = room_event_sequence(states, peer);
    let expected = expected.as_ref();
    assert_eq!(
        actual.as_slice(),
        expected,
        "expected room events for {peer} to be {expected:?}, got {actual:?}"
    );
}

/// Locks the end_call -> join_room rejoin sequence: exactly two Joins, with no
/// Leave after the final one. A Leave sandwiched between the Joins is
/// legitimate: the peer's teardown goodbye can reach the controller before the
/// local end_call does, and observing that Leave is correct behavior.
pub(super) fn assert_room_rejoin_sequence(states: &[CallState], peer: &str) {
    let sequence = room_event_sequence(states, peer);
    let joins = sequence
        .iter()
        .filter(|kind| **kind == RoomEventKind::Join)
        .count();
    assert_eq!(joins, 2, "expected two joins for {peer}, got {sequence:?}");
    let final_join = sequence
        .iter()
        .rposition(|kind| *kind == RoomEventKind::Join)
        .expect("two joins present");
    assert!(
        !sequence[final_join + 1..].contains(&RoomEventKind::Leave),
        "no RoomLeave for {peer} after the final rejoin, got {sequence:?}"
    );
}

pub(super) async fn wait_for_room_leave_count(
    call_states: &Arc<Mutex<Vec<CallState>>>,
    peer: &str,
    expected: usize,
) {
    let mut poll = interval(Duration::from_millis(100));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        poll.tick().await;
        let count = room_leave_count(&call_state_snapshot(call_states), peer);
        if count >= expected {
            info!("observed {count} RoomLeave events for {peer}");
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {expected} RoomLeave events for {peer}, got {count}"
        );
    }
}

pub(super) async fn wait_for_no_extra_room_leave(
    call_states: &Arc<Mutex<Vec<CallState>>>,
    peer: &str,
    expected: usize,
    stability_window: Duration,
) {
    wait_for_room_leave_count(call_states, peer, expected).await;
    let before = room_leave_count(&call_state_snapshot(call_states), peer);
    sleep(stability_window).await;
    let after = room_leave_count(&call_state_snapshot(call_states), peer);
    assert_eq!(
        after, before,
        "expected no extra RoomLeave events for {peer} during {:?}, got {} before and {} after",
        stability_window, before, after
    );
}

/// For fresh pairs, wait for an actual transport observation from each peer.
/// Reconnect and replacement tests must distinguish successive sessions and
/// cannot use a connection reported by an earlier incarnation.
pub(super) async fn wait_for_initial_sessions<HA, HB>(
    a: &ClientHarness<HA>,
    a_peer: &Contact,
    b: &ClientHarness<HB>,
    b_peer: &Contact,
) where
    HA: AudioHost + Send + Sync + Clone + 'static,
    HB: AudioHost + Send + Sync + Clone + 'static,
{
    let peer_on_a = a_peer.get_peer_id();
    let peer_on_b = b_peer.get_peer_id();
    let within = Duration::from_secs(60);
    let (on_a, on_b) = tokio::join!(
        a.session_status_probe
            .wait_for_connected_count(peer_on_a.as_bytes(), 1, within),
        b.session_status_probe
            .wait_for_connected_count(peer_on_b.as_bytes(), 1, within),
    );
    assert!(on_a > 0, "no Connected callback for {peer_on_a}");
    assert!(on_b > 0, "no Connected callback for {peer_on_b}");
}

pub(super) async fn wait_for_sessions<HA, HB>(
    a: &ClientHarness<HA>,
    a_peer: &Contact,
    b: &ClientHarness<HB>,
    b_peer: &Contact,
) where
    HA: AudioHost + Send + Sync + Clone + 'static,
    HB: AudioHost + Send + Sync + Clone + 'static,
{
    // Two-phase wait: confirm both sides have a session entry, then re-check after
    // a poll interval that the SessionState::id is unchanged. Guards against
    // returning during a session-collision replacement where the new owner has not
    // yet stabilized.
    let mut poll = interval(Duration::from_millis(100));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let mut prev_a_id = None;
    let mut prev_b_id = None;
    let mut both_present = false;
    loop {
        poll.tick().await;

        let a_id = a
            .telepathy
            .session(&a_peer.get_peer_id())
            .await
            .map(|s| s.id());
        let b_id = b
            .telepathy
            .session(&b_peer.get_peer_id())
            .await
            .map(|s| s.id());

        if !both_present && a_id.is_some() && b_id.is_some() {
            both_present = true;
            prev_a_id = a_id;
            prev_b_id = b_id;
            continue;
        }

        if both_present && a_id == prev_a_id && b_id == prev_b_id {
            info!("both clients have stable session state");
            break;
        }

        if a_id != prev_a_id || b_id != prev_b_id {
            // session entry swapped (collision replacement); restart the stability window
            both_present = a_id.is_some() && b_id.is_some();
            prev_a_id = a_id;
            prev_b_id = b_id;
        }

        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for both clients to stabilize sessions; a_id={a_id:?}, b_id={b_id:?}"
        );
    }
}

/// Waits until both clients have a `SessionState` registered for the indicated
/// peer AND session ids remain stable across at least one polling interval.
/// Optionally asserts the resulting id differs from a previous id (e.g. to confirm
/// `restart_manager` re-spawned the session).
pub(super) async fn wait_for_stable_session_pair<HA, HB>(
    a: &ClientHarness<HA>,
    a_peer: &PublicKey,
    b: &ClientHarness<HB>,
    b_peer: &PublicKey,
    require_a_id_change: Option<Uuid>,
) where
    HA: AudioHost + Send + Sync + Clone + 'static,
    HB: AudioHost + Send + Sync + Clone + 'static,
{
    let mut poll = interval(Duration::from_millis(100));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut prev_a_id: Option<Uuid> = None;
    let mut prev_b_id: Option<Uuid> = None;
    let mut both_present = false;
    loop {
        poll.tick().await;

        let a_id = a.telepathy.session(a_peer).await.map(|s| s.id());
        let b_id = b.telepathy.session(b_peer).await.map(|s| s.id());

        if !both_present && a_id.is_some() && b_id.is_some() {
            both_present = true;
            prev_a_id = a_id;
            prev_b_id = b_id;
            continue;
        }

        if both_present && a_id == prev_a_id && b_id == prev_b_id {
            // a required replacement that has not landed yet is not a stable end
            // state; keep polling (the deadline below bounds the wait) instead of
            // asserting on the pre-replacement id
            if require_a_id_change.is_some_and(|required| a_id == Some(required)) {
                prev_a_id = a_id;
                prev_b_id = b_id;
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "timed out waiting for client_a session id to change from {a_id:?}"
                );
                continue;
            }
            info!("both clients have stable post-restart session state");
            return;
        }

        if a_id != prev_a_id || b_id != prev_b_id {
            // session entry swapped (collision replacement or restart);
            // restart the stability window
            both_present = a_id.is_some() && b_id.is_some();
            prev_a_id = a_id;
            prev_b_id = b_id;
        }

        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for stable post-restart session pair; a_id={a_id:?}, b_id={b_id:?}"
        );
    }
}

pub(super) async fn wait_for_slot_idle<H>(client: &ClientHarness<H>, peer: &str)
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let mut poll = interval(Duration::from_millis(50));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        poll.tick().await;
        let snapshot = client.telepathy.call_slot().snapshot();
        if snapshot.state == CallSlotState::Idle {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for call slot to become Idle for peer {peer}; last snapshot={snapshot:?}"
        );
    }
}

/// Polls the call slot across a stability window and asserts it does NOT transition
/// into `PendingOutgoing` or `ActiveDirect` for `peer`. Post-room-teardown guard for
/// the stale-start race: a `start_call` permit latched on a session must be discarded
/// by `room_handshake` before returning control to `session_inner`.
pub(super) async fn assert_slot_remains_outside_direct_call_states<H>(
    client: &ClientHarness<H>,
    peer: &PublicKey,
    label: &str,
    window: Duration,
) where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let mut poll = interval(Duration::from_millis(20));
    let deadline = tokio::time::Instant::now() + window;
    loop {
        poll.tick().await;
        let snapshot = client.telepathy.call_slot().snapshot();
        assert!(
            !(snapshot.direct_peer == Some(*peer)
                && matches!(
                    snapshot.state,
                    CallSlotState::PendingOutgoing | CallSlotState::ActiveDirect
                )),
            "{label}: slot entered {:?} for former room peer after end_call; \
             a stale SessionState::start_call permit survived the room teardown. \
             snapshot={snapshot:?}",
            snapshot.state
        );
        if tokio::time::Instant::now() >= deadline {
            return;
        }
    }
}

/// Waits until the call slot is in `RoomCall` state, indicating `join_room` has
/// installed a `RoomState` and acquired the slot for the room.
pub(super) async fn wait_for_slot_room_call<H>(client: &ClientHarness<H>, label: &str)
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let mut poll = interval(Duration::from_millis(50));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        poll.tick().await;
        let snapshot = client.telepathy.call_slot().snapshot();
        if snapshot.state == CallSlotState::RoomCall {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for call slot to reach RoomCall for {label}; last snapshot={snapshot:?}"
        );
    }
}

/// Waits until the call slot is owned by `peer` and in a non-idle pending or
/// active call state, then re-checks across one more poll interval to confirm it
/// does not flip to `Idle` (which would indicate a phantom second negotiation or
/// stale-state leak).
pub(super) async fn wait_for_slot_owned_by<H>(client: &ClientHarness<H>, peer: &PublicKey)
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let mut poll = interval(Duration::from_millis(50));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut observed: Option<CallSlotState> = None;
    loop {
        poll.tick().await;
        let snapshot = client.telepathy.call_slot().snapshot();
        if snapshot.direct_peer == Some(*peer)
            && matches!(
                snapshot.state,
                CallSlotState::PendingOutgoing | CallSlotState::ActiveDirect
            )
        {
            if observed == Some(snapshot.state) {
                return;
            }
            observed = Some(snapshot.state);
            continue;
        }
        if observed.is_some() {
            assert_ne!(
                snapshot.state,
                CallSlotState::Idle,
                "slot flipped to Idle after a successful start_call; \
                 a stale pre-restart state leaking through would manifest as \
                 either a flip to Idle or a different owning peer. \
                 snapshot={snapshot:?}"
            );
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for call slot to be owned by {peer} in a \
             non-idle state; last snapshot={snapshot:?}"
        );
    }
}

/// Cleanup guard for two-client tests. On drop it schedules shutdowns for both
/// clients so an aborted test reaches the same shutdown path as a successful one,
/// preventing `client_b`'s recorder from being left with an unmet `Stopped` count
/// that would surface as a misleading secondary panic after the real assertion
/// failure. `Drop` runs on a multi-thread test worker that owns a tokio runtime
/// handle; `block_in_place` + `block_on` drive the async shutdowns synchronously
/// without cloning the `ClientHarness`.
pub(super) struct TwoClientShutdownGuard<
    'a,
    HA: AudioHost + Send + Sync + Clone + 'static,
    HB: AudioHost + Send + Sync + Clone + 'static,
> {
    pub(super) a: &'a ClientHarness<HA>,
    pub(super) b: &'a ClientHarness<HB>,
    pub(super) dropped: AtomicBool,
}

impl<HA, HB> TwoClientShutdownGuard<'_, HA, HB>
where
    HA: AudioHost + Send + Sync + Clone + 'static,
    HB: AudioHost + Send + Sync + Clone + 'static,
{
    /// Marks the guard as already-handled so its `Drop` becomes a no-op. The
    /// success path calls this immediately before `drop(shutdown_guard)` so the
    /// explicit `shutdown` calls that follow are the only shutdowns that run;
    /// without it `Drop` would fire a redundant `shutdown` after each explicit call.
    pub(super) fn disarm(&self) {
        self.dropped.store(true, Relaxed);
    }
}

impl<HA, HB> Drop for TwoClientShutdownGuard<'_, HA, HB>
where
    HA: AudioHost + Send + Sync + Clone + 'static,
    HB: AudioHost + Send + Sync + Clone + 'static,
{
    fn drop(&mut self) {
        // Success path sets `dropped` so this is a no-op. On panic the
        // guard's `Drop` best-effort shuts down both clients to avoid an
        // unmet `Stopped` expectation surfacing as a misleading secondary panic.
        if self.dropped.swap(true, Relaxed) {
            return;
        }
        let a = self.a;
        let b = self.b;
        let shutdown_both = || async move {
            a.telepathy.shutdown().await;
            b.telepathy.shutdown().await;
        };
        // `Handle::current()` panicking with no runtime is the desired
        // failure mode: a silently-no-op `drop` would leave `client_b`'s recorder
        // with an unmet `Stopped` count.
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(shutdown_both());
        });
    }
}
