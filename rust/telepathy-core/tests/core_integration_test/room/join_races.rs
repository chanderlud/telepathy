//! Race-hunt reproductions: room_controller scope.
//! See docs/findings/2026-12-01-core-race-hunt/room_controller.md

use crate::common::{
    CallbackCapturingAudioHost, CallbackSpec, ClientHarness, DEFAULT_SAMPLE_RATE,
    DeviceSelectionOperation, DeviceSelectionProbe, InputSampleRateGate, MOCK_DEVICE_ID,
    ManagerLifecycle, OutputOpenGate, RecordingOutput, SequencedInput, StreamErrorProbe,
    build_client, build_client_with, call_state_snapshot, init_test_tracing, log_lines_containing,
    observe, room_join_count, shared_relay_map, sorted_room_members, wait_for_room_join_count,
    wait_for_room_leave_count, wait_for_sessions,
};
use crate::signals::Gate;
use iroh::SecretKey;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{
    AudioDeviceList, AudioHost, DeviceError, MockAudioHost, MockAudioInput, MockAudioOutput,
};
use telepathy_audio::internal::traits::{AudioInput, AudioOutput};
use telepathy_audio::io::StreamErrorCallback;
use telepathy_core::internal::call::slot::{CallSlotSnapshot, CallSlotState};
use telepathy_core::types::{CallState, CodecConfig, Contact, ManagerState};
use tokio::sync::Notify;
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;

/// Bound on steps that take milliseconds, so a wedged controller fails the test's own
/// assertion before nextest's 60 s slow timeout.
const ORPHAN_STEP_BOUND: Duration = Duration::from_secs(8);

/// Parks the room controller's `open_input`. `AudioHost` is synchronous, so this blocks
/// the worker thread that polls the controller.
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

/// A listener's host: every leg plays into one recording, and `open_output` parks on
/// a gate once the test installs one.
#[derive(Clone)]
struct ListenerHost {
    inner: MockAudioHost<MockAudioInput, RecordingOutput>,
    output_gate: Arc<Mutex<Option<OutputOpenGate>>>,
}

impl AudioHost for ListenerHost {
    type InputStream = <MockAudioHost<MockAudioInput, RecordingOutput> as AudioHost>::InputStream;
    type OutputStream = <MockAudioHost<MockAudioInput, RecordingOutput> as AudioHost>::OutputStream;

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
        self.inner.open_input(device_id, error_callback)
    }

    fn open_output(
        &self,
        device_id: Option<&str>,
        error_callback: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioOutput + Send + 'static, u32, Self::OutputStream), DeviceError> {
        let gate = self.output_gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.wait();
        }
        self.inner.open_output(device_id, error_callback)
    }
}

/// Finding `room_controller-1`: the join owns the slot but has not published its
/// `RoomState` yet. A hang-up in that window must still cancel it.
#[tokio::test(flavor = "multi_thread")]
async fn race_room_controller_end_call_during_pre_publication_join_is_dropped() {
    init_test_tracing();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let device_probe = DeviceSelectionProbe::default();
    let setup_gate = InputSampleRateGate::default();
    let host = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
        .with_device_selection_probe(device_probe.clone())
        .with_input_sample_rate_gate(setup_gate.clone());
    let client = Arc::new(
        build_client(
            shared_relay_map(),
            SecretKey::generate(),
            vec![],
            &CodecConfig::new(true, true, 5.0),
            host,
            call_states.clone(),
        )
        .await,
    );
    client
        .telepathy
        .set_input_device(Some(MOCK_DEVICE_ID.to_string()))
        .await;

    // The gate blocks inside the join's own poll, so the join needs a task of its own.
    let join_task = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.telepathy.join_room(vec![]).await })
    };
    device_probe
        .wait_for(DeviceSelectionOperation::InputSampleRate, MOCK_DEVICE_ID, 1)
        .await;
    let owner_while_parked = client.telepathy.call_slot().snapshot();
    assert_eq!(
        owner_while_parked.state,
        CallSlotState::RoomCall,
        "precondition: join_room must already own the RoomCall slot while parked in plan_room_capture"
    );
    assert!(
        client.telepathy.current_room_generation().await.is_none(),
        "precondition: RoomState must not be published before the controller reports ready"
    );

    timeout(Duration::from_secs(20), client.telepathy.end_call())
        .await
        .expect(
            "end_call must return while the join is parked before publication; a fix that tears the join down may wait for the bounded slot release",
        );

    setup_gate.release();
    let join_result = join_task.await.expect("join task must not panic");

    // Settle before asserting so a failure cannot leave a live controller behind.
    let room_after_hangup = client.telepathy.current_room_generation().await;
    let slot_after_hangup = client.telepathy.call_slot().snapshot();
    let states_after_hangup = call_state_snapshot(&call_states);
    if slot_after_hangup.state != CallSlotState::Idle {
        let _ = timeout(Duration::from_secs(20), client.telepathy.end_call()).await;
    }
    client.telepathy.shutdown().await;

    assert!(
        join_result.is_ok(),
        "join_room should resolve: {join_result:?}"
    );
    assert!(
        room_after_hangup.is_none(),
        "end_call during the pre-publication join window must cancel the in-flight join: room_generation={room_after_hangup:?} slot={slot_after_hangup:?} states={states_after_hangup:?}"
    );
    assert_slot_idle_after(&slot_after_hangup);
    assert!(
        !states_after_hangup
            .iter()
            .any(|state| matches!(state, CallState::Waiting | CallState::Connected)),
        "no Waiting/Connected observation may be delivered for a join the user already hung up on: {states_after_hangup:?}"
    );
}

fn assert_slot_idle_after(snapshot: &CallSlotSnapshot) {
    assert_eq!(
        snapshot.state,
        CallSlotState::Idle,
        "the RoomCall slot must be released once the hung-up join is torn down; slot={snapshot:?}"
    );
}

fn call_slot<H>(client: &ClientHarness<H>) -> CallSlotSnapshot
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    client.telepathy.call_slot().snapshot()
}

async fn wait_for_slot_idle<H>(
    client: &ClientHarness<H>,
    bound: Duration,
) -> Option<CallSlotSnapshot>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let deadline = tokio::time::Instant::now() + bound;
    loop {
        let snapshot = call_slot(client);
        if snapshot.state == CallSlotState::Idle {
            return Some(snapshot);
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        sleep(Duration::from_millis(10)).await;
    }
}

/// Finding `room_controller-2`: a join dropped while it plans its capture must release
/// the slot before any input opens. Without the input gate the mock input opens in
/// microseconds, and the assertions would race the cleanup of an orphaned controller.
#[tokio::test(flavor = "multi_thread")]
async fn race_room_controller_dropped_pre_spawn_join_leaks_room_call_slot() {
    init_test_tracing();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let device_probe = DeviceSelectionProbe::default();
    let setup_gate = InputSampleRateGate::default();
    let input_open_gate = InputOpenGate::default();
    let host = InputOpenGatedHost {
        inner: CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
            .with_device_selection_probe(device_probe.clone())
            .with_input_sample_rate_gate(setup_gate.clone()),
        input_open_gate: input_open_gate.clone(),
    };
    let client = Arc::new(
        build_client(
            shared_relay_map(),
            SecretKey::generate(),
            vec![],
            &CodecConfig::new(true, true, 5.0),
            host,
            call_states.clone(),
        )
        .await,
    );
    client
        .telepathy
        .set_input_device(Some(MOCK_DEVICE_ID.to_string()))
        .await;

    let join_task = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.telepathy.join_room(vec![]).await })
    };
    device_probe
        .wait_for(DeviceSelectionOperation::InputSampleRate, MOCK_DEVICE_ID, 1)
        .await;
    let owner_while_parked = call_slot(&client);
    assert_eq!(
        owner_while_parked.state,
        CallSlotState::RoomCall,
        "precondition: join_room must already own the RoomCall slot while parked in plan_room_capture"
    );
    assert!(
        client.telepathy.current_room_generation().await.is_none(),
        "precondition: no RoomState may exist before the controller is spawned"
    );

    // The abort takes effect only once the poll yields, after it has spawned the
    // controller.
    join_task.abort();
    setup_gate.release();
    let aborted = join_task
        .await
        .expect_err("aborted join task must not complete");

    // If the slot is released without an input open, the retry's controller must not park
    // on the gate.
    let orphan_parked_in_input_open = input_open_gate.wait_entered_or_slot_idle(&client).await;
    let slot_after_abort = call_slot(&client);
    let room_after_abort = client.telepathy.current_room_generation().await;
    if slot_after_abort.state == CallSlotState::Idle {
        input_open_gate.release();
    }

    let end_call = timeout(ORPHAN_STEP_BOUND, client.telepathy.end_call()).await;
    let retry = match timeout(ORPHAN_STEP_BOUND, client.telepathy.join_room(vec![])).await {
        Ok(Ok(_)) => "ok".to_string(),
        Ok(Err(error)) => format!("error: {error}"),
        Err(elapsed) => format!("timed out: {elapsed}"),
    };
    let slot_after_retry = call_slot(&client);

    // A retry that succeeded owns the slot itself, so wait only after a failed one.
    let slot_after_orphan_released = if retry != "ok" {
        input_open_gate.release();
        wait_for_slot_idle(&client, ORPHAN_STEP_BOUND).await
    } else {
        None
    };

    // Settle: tear down whatever the retry published before asserting.
    let _ = timeout(ORPHAN_STEP_BOUND, client.telepathy.end_call()).await;
    let _ = timeout(ORPHAN_STEP_BOUND, client.telepathy.shutdown()).await;

    assert!(
        aborted.is_cancelled(),
        "the join task must have been cancelled: {aborted}"
    );
    assert!(
        end_call.is_ok(),
        "end_call must return after an aborted join"
    );
    assert!(
        room_after_abort.is_none(),
        "precondition: the dropped join must not publish RoomState; the orphan stays inside setup_input"
    );
    assert_eq!(
        slot_after_abort.state,
        CallSlotState::Idle,
        "a dropped pre-spawn join_room must release the RoomCall slot: orphan_parked_in_input_open={orphan_parked_in_input_open} slot={slot_after_abort:?} slot_after_gate_release={slot_after_orphan_released:?}"
    );
    assert_eq!(
        retry, "ok",
        "a retry after the dropped join must acquire the slot (CallAlreadyActive means the slot leaked); slot_after_retry={slot_after_retry:?}"
    );
}

/// Finding `room_controller-3`: the controller has not published a room yet, so the
/// manager teardown finds none to stop. Shutdown must still end it.
#[tokio::test(flavor = "multi_thread")]
async fn race_room_controller_shutdown_never_returns_while_join_controller_is_in_setup() {
    init_test_tracing();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let device_probe = DeviceSelectionProbe::default();
    let setup_gate = InputSampleRateGate::default();
    let input_open_gate = InputOpenGate::default();
    let host = InputOpenGatedHost {
        inner: CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
            .with_device_selection_probe(device_probe.clone())
            .with_input_sample_rate_gate(setup_gate.clone()),
        input_open_gate: input_open_gate.clone(),
    };
    let client = Arc::new(
        build_client(
            shared_relay_map(),
            SecretKey::generate(),
            vec![],
            &CodecConfig::new(true, true, 5.0),
            host,
            call_states.clone(),
        )
        .await,
    );
    client
        .telepathy
        .set_input_device(Some(MOCK_DEVICE_ID.to_string()))
        .await;

    let join_task = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.telepathy.join_room(vec![]).await })
    };
    device_probe
        .wait_for(DeviceSelectionOperation::InputSampleRate, MOCK_DEVICE_ID, 1)
        .await;
    assert_eq!(
        call_slot(&client).state,
        CallSlotState::RoomCall,
        "precondition: join_room must own the RoomCall slot while parked in plan_room_capture"
    );

    setup_gate.release();

    let controller_parked = input_open_gate.wait_entered_or_slot_idle(&client).await;
    let slot_while_parked = call_slot(&client);
    let room_while_parked = client.telepathy.current_room_generation().await;
    assert!(
        controller_parked,
        "precondition: the room controller must be parked inside open_input; slot={slot_while_parked:?}"
    );
    assert!(
        room_while_parked.is_none(),
        "precondition: no RoomState may be published while the controller is still in setup_input"
    );

    let shutdown_task = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.telepathy.shutdown().await })
    };
    // The manager exits after its teardown has looked for a published room. If the input
    // opened earlier, the controller could publish first and the result would depend on
    // scheduling.
    timeout(ORPHAN_STEP_BOUND, client.telepathy.wait_for_manager_exit())
        .await
        .expect("the manager must exit before the input gate opens");
    input_open_gate.release();

    let join_outcome = match timeout(ORPHAN_STEP_BOUND, join_task).await {
        Err(_) => "still pending".to_string(),
        Ok(Err(join_error)) => format!("join task failed: {join_error}"),
        Ok(Ok(Ok(_))) => "Ok: the join completed".to_string(),
        Ok(Ok(Err(error))) => format!("Err: {error}"),
    };
    let room_after_shutdown = client.telepathy.current_room_generation().await;
    let shutdown_finished = timeout(ORPHAN_STEP_BOUND, shutdown_task).await.is_ok();

    // If a room was published after all, hang up so that the blocked shutdown can finish.
    let _ = timeout(ORPHAN_STEP_BOUND, client.telepathy.end_call()).await;
    let _ = timeout(ORPHAN_STEP_BOUND, client.telepathy.shutdown()).await;

    assert!(
        shutdown_finished,
        "BUG room_controller-3: shutdown() never returned while a room controller was parked in setup_input; \
         join outcome: {join_outcome}; room generation after shutdown began: {room_after_shutdown:?}; \
         slot while parked: {slot_while_parked:?}"
    );
}

/// The first manager lifetime ends before the room is published, and the second one is
/// still starting at shutdown, so neither teardown finds the room.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_published_between_two_manager_lifetimes_ends_at_shutdown() {
    init_test_tracing();
    let input_open_gate = InputOpenGate::default();
    let host = InputOpenGatedHost {
        inner: CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new()),
        input_open_gate: input_open_gate.clone(),
    };
    let second_start = Gate::default();
    let manager_state = {
        let (starts, second_start) = (Arc::new(AtomicUsize::new(0)), second_start.clone());
        observe(move |state| {
            let hold = matches!(state, ManagerState::Starting)
                && starts.fetch_add(1, Ordering::SeqCst) == 1;
            let second_start = second_start.clone();
            Box::pin(async move {
                if hold {
                    second_start.pass().await;
                }
            })
        })
    };
    let client = Arc::new(
        build_client_with(
            shared_relay_map(),
            SecretKey::generate(),
            vec![],
            &CodecConfig::new(true, true, 5.0),
            host,
            Arc::default(),
            CallbackSpec {
                lifecycle: ManagerLifecycle::Restartable,
                manager_state: Some(manager_state),
                ..Default::default()
            },
        )
        .await,
    );
    let join_task = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.telepathy.join_room(vec![]).await })
    };
    timeout(ORPHAN_STEP_BOUND, input_open_gate.entered_notify.notified())
        .await
        .expect("the room controller opens the microphone");

    client
        .telepathy
        .set_identity(&SecretKey::generate().to_bytes(), Vec::new(), Vec::new())
        .await
        .unwrap();
    timeout(ORPHAN_STEP_BOUND, second_start.wait_entered())
        .await
        .expect("the first lifetime ends without the unpublished room");
    input_open_gate.release();
    let joined = timeout(ORPHAN_STEP_BOUND, join_task).await.unwrap();
    assert!(
        joined.unwrap().unwrap().is_some(),
        "precondition: a join outlives the manager lifetime it started in"
    );
    assert_eq!(call_slot(&client).state, CallSlotState::RoomCall);

    let shutdown = timeout(ORPHAN_STEP_BOUND, client.telepathy.shutdown()).await;

    let slot = call_slot(&client);
    client.telepathy.end_call().await;
    assert!(shutdown.is_ok(), "shutdown waits for a room nobody ended");
    assert_eq!(slot.state, CallSlotState::Idle);
}

/// Whoever cancels a join can start the next call as soon as the join has returned.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_join_returns_once_its_room_has_released_the_slot() {
    init_test_tracing();
    let input_open_gate = InputOpenGate::default();
    let host = InputOpenGatedHost {
        inner: CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new()),
        input_open_gate: input_open_gate.clone(),
    };
    let client = Arc::new(
        build_client(
            shared_relay_map(),
            SecretKey::generate(),
            vec![],
            &CodecConfig::new(true, true, 5.0),
            host,
            Arc::default(),
        )
        .await,
    );
    let operation = CancellationToken::new();
    let mut join_task = tokio::spawn({
        let (client, operation) = (Arc::clone(&client), operation.clone());
        async move {
            client
                .telepathy
                .join_room_with_operation(vec![], &operation)
                .await
        }
    });
    timeout(ORPHAN_STEP_BOUND, input_open_gate.entered_notify.notified())
        .await
        .expect("the room controller opens the microphone");

    operation.cancel();
    let early = timeout(Duration::from_millis(200), &mut join_task).await;
    input_open_gate.release();
    assert!(early.is_err(), "the room still opened its microphone");
    let joined = timeout(ORPHAN_STEP_BOUND, join_task).await.unwrap();

    assert!(joined.unwrap().unwrap().is_none());
    assert_slot_idle_after(&call_slot(&client));
    client.telepathy.shutdown().await;
}

/// Finding `room_controller-3` before the controller exists: `shutdown()` has nothing to
/// wait for and returns, so the join must notice the shutdown itself when its device
/// query returns.
#[tokio::test(flavor = "multi_thread")]
async fn race_room_controller_shutdown_during_pre_spawn_join_publishes_no_room() {
    init_test_tracing();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let device_probe = DeviceSelectionProbe::default();
    let setup_gate = InputSampleRateGate::default();
    let input_open_gate = InputOpenGate::default();
    let host = InputOpenGatedHost {
        inner: CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
            .with_device_selection_probe(device_probe.clone())
            .with_input_sample_rate_gate(setup_gate.clone()),
        input_open_gate: input_open_gate.clone(),
    };
    let client = Arc::new(
        build_client(
            shared_relay_map(),
            SecretKey::generate(),
            vec![],
            &CodecConfig::new(true, true, 5.0),
            host,
            call_states.clone(),
        )
        .await,
    );
    client
        .telepathy
        .set_input_device(Some(MOCK_DEVICE_ID.to_string()))
        .await;

    let join_task = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.telepathy.join_room(vec![]).await })
    };
    device_probe
        .wait_for(DeviceSelectionOperation::InputSampleRate, MOCK_DEVICE_ID, 1)
        .await;
    assert_eq!(
        call_slot(&client).state,
        CallSlotState::RoomCall,
        "precondition: join_room must own the RoomCall slot while parked in plan_room_capture"
    );

    let shutdown_task = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.telepathy.shutdown().await })
    };
    let shutdown_finished = timeout(ORPHAN_STEP_BOUND, shutdown_task).await.is_ok();

    setup_gate.release();
    input_open_gate.release();
    let join_outcome = match timeout(ORPHAN_STEP_BOUND, join_task).await {
        Err(_) => "still pending".to_string(),
        Ok(Err(join_error)) => format!("join task failed: {join_error}"),
        Ok(Ok(result)) => format!("{result:?}"),
    };
    let room_after_join = client.telepathy.current_room_generation().await;
    let slot_after_join = wait_for_slot_idle(&client, ORPHAN_STEP_BOUND).await;
    let input_opened = input_open_gate.was_entered();
    let states = call_state_snapshot(&call_states);

    // Settle: on a broken build a live room controller survives the shutdown.
    let _ = timeout(ORPHAN_STEP_BOUND, client.telepathy.end_call()).await;
    let _ = timeout(ORPHAN_STEP_BOUND, client.telepathy.shutdown()).await;

    assert!(
        shutdown_finished,
        "shutdown must return while the join is parked before its controller exists"
    );
    assert_eq!(
        join_outcome, "Ok(None)",
        "the join must resolve once its device query returns"
    );
    assert!(
        room_after_join.is_none() && !input_opened,
        "a join interrupted by shutdown must not spawn a controller or publish a room after shutdown returned: \
         room_generation={room_after_join:?} input_opened={input_opened} states={states:?}"
    );
    assert!(
        slot_after_join.is_some(),
        "the RoomCall slot must be released once the join observes the shutdown; slot={:?}",
        call_slot(&client)
    );
    assert!(
        !states
            .iter()
            .any(|state| matches!(state, CallState::Waiting | CallState::Connected)),
        "no Waiting/Connected may be delivered for a join interrupted by shutdown: {states:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn dropped_join_after_spawn_keeps_slot_until_controller_finishes_input_setup() {
    init_test_tracing();
    let gate = InputOpenGate::default();
    let states = Arc::new(Mutex::new(Vec::new()));
    let client = build_client(
        shared_relay_map(),
        SecretKey::generate(),
        vec![],
        &CodecConfig::new(true, true, 5.0),
        InputOpenGatedHost {
            inner: CallbackCapturingAudioHost::new(
                StreamErrorProbe::new(),
                StreamErrorProbe::new(),
            ),
            input_open_gate: gate.clone(),
        },
        states.clone(),
    )
    .await;

    // Drop the actual join future while its controller is blocked in open_input.
    // The controller alone can release this owner once the device returns.
    tokio::select! {
        result = client.telepathy.join_room(vec![]) => panic!("join finished before input opened: {result:?}"),
        result = timeout(ORPHAN_STEP_BOUND, gate.entered_notify.notified()) => result.unwrap(),
    }
    let owner = call_slot(&client);
    let restart = client.telepathy.restart_manager().await;
    gate.release();
    assert_eq!(owner.state, CallSlotState::RoomCall);
    assert_eq!(
        restart.unwrap_err().to_string(),
        telepathy_core::internal::error::Error::from(
            telepathy_core::internal::error::ErrorKind::ManagerRestartDuringCall
        )
        .to_string()
    );
    timeout(
        ORPHAN_STEP_BOUND,
        client.telepathy.call_slot().wait_for_release(owner),
    )
    .await
    .expect("controller should relinquish the dropped join");
    assert!(client.telepathy.current_room_generation().await.is_none());
    assert!(call_state_snapshot(&states).is_empty());

    client.telepathy.join_room(vec![]).await.unwrap();
    assert_ne!(call_slot(&client), owner);
    assert!(client.telepathy.current_room_generation().await.is_some());
    client.telepathy.end_call().await;
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn manager_iteration_change_during_input_setup_preserves_hangup() {
    use telepathy_core::internal::error::{Error, ErrorKind};

    init_test_tracing();
    let key = SecretKey::generate();
    let gate = InputOpenGate::default();
    let states = Arc::new(Mutex::new(Vec::new()));
    let client = build_client_with(
        shared_relay_map(),
        key.clone(),
        vec![],
        &CodecConfig::new(true, true, 5.0),
        InputOpenGatedHost {
            inner: CallbackCapturingAudioHost::new(
                StreamErrorProbe::new(),
                StreamErrorProbe::new(),
            ),
            input_open_gate: gate.clone(),
        },
        states.clone(),
        CallbackSpec {
            lifecycle: ManagerLifecycle::RevisionCycles(2),
            ..Default::default()
        },
    )
    .await;

    let mut join = std::pin::pin!(client.telepathy.join_room(vec![]));
    tokio::select! {
        result = &mut join => panic!("join finished before input opened: {result:?}"),
        result = timeout(ORPHAN_STEP_BOUND, gate.entered_notify.notified()) => result.unwrap(),
    }
    // Reapplying the identity cancels the old iteration. A second join must
    // cross readiness for the replacement before it can observe the busy slot.
    let replacement = timeout(ORPHAN_STEP_BOUND, async {
        client
            .telepathy
            .set_identity(&key.to_bytes(), Vec::new(), Vec::new())
            .await
            .unwrap();
        client.telepathy.join_room(vec![]).await
    })
    .await;
    let mut hangup = std::pin::pin!(client.telepathy.end_call());
    let waiting_for_controller = futures_util::poll!(&mut hangup).is_pending();
    gate.release();
    assert_eq!(
        replacement.unwrap().unwrap_err().to_string(),
        Error::from(ErrorKind::CallAlreadyActive).to_string()
    );
    assert!(
        waiting_for_controller,
        "iteration teardown lost the unpublished join"
    );
    let (result, ()) = timeout(ORPHAN_STEP_BOUND, async { tokio::join!(join, hangup) })
        .await
        .unwrap();
    result.unwrap();
    assert_slot_idle_after(&call_slot(&client));
    assert!(client.telepathy.current_room_generation().await.is_none());
    assert!(call_state_snapshot(&states).is_empty());
    client.telepathy.shutdown().await;
}

/// ROOMX-03: the new session has not joined, so the room must not show the member as
/// present.
#[tokio::test(flavor = "multi_thread")]
async fn roomx_03_a_session_replaced_while_its_speaker_opens_is_not_admitted() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec = CodecConfig::new(true, true, 5.0);
    let (key_a, key_b) = loop {
        let local = SecretKey::generate();
        let member = SecretKey::generate();
        if local.public() > member.public() {
            break (local, member);
        }
    };
    let contact_a = Contact::new("Amara Osei".into(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Søren Ødegård".into(), key_b.public().to_string()).unwrap();
    let peer_b = contact_b.get_peer_id();
    let room = sorted_room_members(&contact_a, &contact_b);
    let states = Arc::new(Mutex::new(Vec::new()));
    let gate = OutputOpenGate::default();
    let host = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
        .with_output_open_gate(gate.clone());
    let local = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec,
        host,
        states.clone(),
    )
    .await;
    let member = build_client(
        relay_map,
        key_b.clone(),
        vec![contact_a.clone()],
        &codec,
        MockAudioHost::<MockAudioInput, MockAudioOutput>::default(),
        Default::default(),
    )
    .await;
    local.telepathy.start_session(&contact_b).await;
    member.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&local, &contact_b, &member, &contact_a).await;
    let joining = local.telepathy.session_id(&peer_b).await.unwrap();

    local.telepathy.join_room(room.clone()).await.unwrap();
    member.telepathy.join_room(room.clone()).await.unwrap();
    let parked = gate.clone();
    tokio::task::spawn_blocking(move || parked.wait_until_entered())
        .await
        .unwrap();

    let replacement = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec,
        MockAudioHost::<MockAudioInput, MockAudioOutput>::default(),
        Default::default(),
    )
    .await;
    replacement.telepathy.start_session(&contact_a).await;
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let current = local.telepathy.session_id(&peer_b).await;
            if current.is_some_and(|id| id != joining) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the replacement becomes the current session");
    assert_eq!(
        room_join_count(&call_state_snapshot(&states), &peer_b.to_string()),
        0
    );
    gate.release();
    let member_id = peer_b.to_string();
    let joins = || room_join_count(&call_state_snapshot(&states), &member_id);
    let handled = async {
        while joins() == 0
            && log_lines_containing(&["room_join_replaced_during_setup", &member_id]).is_empty()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), handled)
        .await
        .expect("the room answers the replaced session's join");
    let admitted = joins();
    replacement.telepathy.join_room(room).await.unwrap();
    wait_for_room_join_count(&states, &peer_b.to_string(), 1).await;
    replacement.telepathy.shutdown().await;
    member.telepathy.shutdown().await;
    local.telepathy.shutdown().await;
    assert_eq!(admitted, 0, "the replaced session was admitted");
}

/// The leg that the member left reports its end once the room has taken it out, and that
/// must not end the new leg on the same connection. Opening a speaker for a third member
/// keeps the room busy until the rejoin waits.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_rejoins_on_its_session_is_heard_again() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    // Without the codec the listener records the frame numbers the speaker sent.
    let codec = CodecConfig::new(false, false, 5.0);
    let (key_a, key_b, key_c) = (
        SecretKey::generate(),
        SecretKey::generate(),
        SecretKey::generate(),
    );
    let contact_a = Contact::new("Amara Osei".into(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Søren Ødegård".into(), key_b.public().to_string()).unwrap();
    let contact_c = Contact::new("Lin Mei 林美".into(), key_c.public().to_string()).unwrap();
    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id().to_string();
    let peer_c = contact_c.get_peer_id().to_string();
    let mut room = vec![peer_a.clone(), peer_b.clone(), peer_c.clone()];
    room.sort();
    let playback = RecordingOutput::default();
    let output_gate = Arc::new(Mutex::new(None));
    let listener_states = Arc::new(Mutex::new(Vec::new()));
    let speaker_states = Arc::new(Mutex::new(Vec::new()));
    let listener = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone(), contact_c.clone()],
        &codec,
        ListenerHost {
            inner: MockAudioHost::new(
                MockAudioInput::default(),
                DEFAULT_SAMPLE_RATE,
                playback.clone(),
                DEFAULT_SAMPLE_RATE,
            ),
            output_gate: output_gate.clone(),
        },
        listener_states.clone(),
    )
    .await;
    let speaker = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone(), contact_c.clone()],
        &codec,
        MockAudioHost::new(
            SequencedInput::new(DEFAULT_SAMPLE_RATE),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        speaker_states.clone(),
    )
    .await;
    let third = build_client(
        relay_map,
        key_c,
        vec![contact_a.clone(), contact_b.clone()],
        &codec,
        MockAudioHost::<MockAudioInput, MockAudioOutput>::default(),
        Default::default(),
    )
    .await;
    third.telepathy.set_muted(true);
    listener.telepathy.start_session(&contact_b).await;
    listener.telepathy.start_session(&contact_c).await;
    speaker.telepathy.start_session(&contact_c).await;
    wait_for_sessions(&listener, &contact_b, &speaker, &contact_a).await;
    wait_for_sessions(&listener, &contact_c, &third, &contact_a).await;
    wait_for_sessions(&speaker, &contact_c, &third, &contact_b).await;

    listener.telepathy.join_room(room.clone()).await.unwrap();
    speaker.telepathy.join_room(room.clone()).await.unwrap();
    wait_for_room_join_count(&listener_states, &peer_b, 1).await;

    // The listener's room parks while it opens a speaker for the third member.
    let gate = OutputOpenGate::default();
    *output_gate.lock().unwrap() = Some(gate.clone());
    third.telepathy.join_room(room.clone()).await.unwrap();
    let parked = gate.clone();
    tokio::task::spawn_blocking(move || parked.wait_until_entered())
        .await
        .unwrap();

    // The listener's session answers a rejoin before it hands the rejoin to the room.
    // Once the speaker hears that answer, its leave and its rejoin both wait there.
    speaker.telepathy.end_call().await;
    wait_for_slot_idle(&speaker, Duration::from_secs(30))
        .await
        .expect("the speaker leaves the room");
    speaker.telepathy.join_room(room).await.unwrap();
    wait_for_room_join_count(&speaker_states, &peer_a, 2).await;
    gate.release();
    wait_for_room_join_count(&listener_states, &peer_b, 2).await;

    // Once the third member has left, only the speaker's leg plays.
    third.telepathy.end_call().await;
    wait_for_room_leave_count(&listener_states, &peer_c, 1).await;
    let heard = playback.frames().len();
    playback.wait_for_frames(heard + 50).await;

    third.telepathy.shutdown().await;
    speaker.telepathy.shutdown().await;
    listener.telepathy.shutdown().await;
}
