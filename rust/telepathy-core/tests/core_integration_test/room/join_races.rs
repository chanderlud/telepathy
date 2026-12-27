//! Race-hunt reproductions: room_controller scope.
//! See docs/findings/2026-12-01-core-race-hunt/room_controller.md

use crate::common::{
    CallbackCapturingAudioHost, CallbackSpec, ClientHarness, DEFAULT_SAMPLE_RATE,
    DeviceSelectionOperation, DeviceSelectionProbe, InputSampleRateGate, MOCK_DEVICE_ID,
    ManagerLifecycle, OutputOpenGate, RecordingOutput, SequencedInput, StreamErrorProbe,
    build_client, build_client_with, call_state_snapshot, init_test_tracing, log_lines_containing,
    room_join_count, shared_relay_map, sorted_room_members, wait_for_room_join_count,
    wait_for_room_leave_count, wait_for_sessions,
};
use iroh::SecretKey;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{
    AudioDeviceList, AudioHost, DeviceError, MockAudioHost, MockAudioInput, MockAudioOutput,
};
use telepathy_audio::internal::traits::{AudioInput, AudioOutput};
use telepathy_audio::io::StreamErrorCallback;
use telepathy_core::internal::call::slot::{CallSlotSnapshot, CallSlotState};
use telepathy_core::types::{CallState, CodecConfig, Contact};
use tokio::sync::Notify;
use tokio::time::{sleep, timeout};

/// Bound for every step of the room_controller-2 reproduction. Each step
/// completes in milliseconds; the bound only exists so a wedged controller
/// surfaces as the test's own assertion rather than nextest's 60 s slow
/// timeout.
const ORPHAN_STEP_BOUND: Duration = Duration::from_secs(8);

/// Thread-blocking gate in front of the room controller's `open_input`.
///
/// `AudioHost` is synchronous, so (like the harness `InputSampleRateGate` and
/// `OutputOpenGate`) the gate parks the worker thread that polls the
/// controller on a `Condvar`. Entering the gate is recorded so the test can
/// wait on it as a positive condition instead of sleeping.
#[derive(Clone, Default)]
struct InputOpenGate {
    entered: Arc<AtomicBool>,
    entered_notify: Arc<Notify>,
    released: Arc<(Mutex<bool>, Condvar)>,
}

impl InputOpenGate {
    /// Parks the calling thread inside `open_input` until [`Self::release`].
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

    /// Whether any controller has called `open_input` on this host.
    fn was_entered(&self) -> bool {
        self.entered.load(Ordering::SeqCst)
    }

    /// Resolves once an orphaned controller has parked inside `open_input`, or
    /// once the call slot is already idle, which is what a fixed build does:
    /// it tears the orphan down before any input is opened.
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

/// Harness host whose `open_input` parks on [`InputOpenGate`].
///
/// Everything else is delegated unchanged to `CallbackCapturingAudioHost`, so
/// its `InputSampleRateGate` still parks the join inside `plan_room_capture` and its
/// `DeviceSelectionProbe` still records device selections. The controller's
/// `setup_input` is the only caller of `open_input` before publication, so
/// the gate holds exactly the orphaned controller.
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

/// Finding `room_controller-1`
/// (docs/findings/2026-12-01-core-race-hunt/room_controller.md#room_controller-1).
///
/// Mechanism: `TelepathyHandle::end_call` resolves the owner snapshot to a teardown
/// handle at observation time. For a `RoomCall` owner it only knows two handles:
/// the published `room_state` (`end_call.notify_one()`) and, after publication, the
/// controller's cleanup. `join_room_with_operation` acquires the `RoomCall` slot and
/// installs the pending admission, then awaits `plan_room_capture`, the handle lock, and the
/// controller's `ready` signal *before* `room_state` is published. Across that window
/// `end_call` finds `owner.state == RoomCall` but `room_state == None` and
/// `direct_peer == None`, so it logs `end_call failed to end anything` and returns
/// without signalling the in-flight join. The join then publishes `RoomState` and the
/// user is placed into the room they just hung up on. The only cancellation path for
/// a pre-publication join is the private `operation` token, which the public API
/// never wires to `end_call`.
///
/// Interleaving forced by this test:
/// 1. `join_room` acquires the slot (`RoomCall`) and installs the admission, then
///    parks inside `plan_room_capture` (pre-spawn) on `host.input_sample_rate`, which the
///    `InputSampleRateGate` holds; the first hit is observed through
///    `DeviceSelectionProbe`.
/// 2. The user calls `end_call()`; the precondition asserts the slot is `RoomCall` and
///    no `RoomState` exists, so this is exactly the unhandled window.
/// 3. The gate is released and the join spawns its controller, publishes `RoomState`
///    and delivers `Waiting`.
///
/// Fails on current code at `"end_call during the pre-publication join window must ..."`:
/// `current_room_generation()` is `Some(..)`, the slot is still `RoomCall`, and the
/// frontend received `Waiting` for a room the user already left.
///
/// Fix direction: give `end_call` a handle for an unpublished `RoomCall` owner — e.g.
/// carry a per-join cancellation token in the `PendingRoomAdmission` (the registry
/// already keys on the exact `CallSlotSnapshot`) that `join_room_with_operation`
/// selects on at each pre-publication await, releasing the slot and finishing the
/// admission the same way the `operation` branches do.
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

    // Step 1: join_room runs on its own task (the gate blocks inside its own poll)
    // and parks in plan_room_capture after claiming the slot and installing the admission.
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

    // Step 2: the user hangs up on the still-unpublished join.
    timeout(Duration::from_secs(20), client.telepathy.end_call())
        .await
        .expect(
            "end_call must return while the join is parked before publication; a fix that tears the join down may wait for the bounded slot release",
        );

    // Step 3: let the join continue; it spawns its controller and publishes.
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

/// Like `assert_call_slot_idle`, but checks an already-captured snapshot taken
/// before shutdown (the shared helper reads the live slot).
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

/// Bounded poll for the call slot to become idle. Returns the idle snapshot, or
/// `None` if the bound elapsed while the slot was still owned.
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

/// Finding `room_controller-2`
/// (docs/findings/2026-12-01-core-race-hunt/room_controller.md#room_controller-2).
///
/// Mechanism: `join_room_with_operation` claims the `RoomCall` slot and installs
/// the pending admission, then runs `plan_room_capture`, the handle lock and the controller
/// spawn before it first yields at `ready_receiver`. A dropped future therefore
/// always leaves an orphaned controller behind, and nothing tells that controller
/// to stop: its only teardown signals are `end_sessions`, `operation` and
/// `end_call`, none of which a dropped caller fires. The orphan only releases the
/// slot after it finishes `setup_input` and observes `ready_sender.send` failing
/// (the `publication_received == false` cleanup). Until then the slot is
/// `RoomCall` with no `RoomState`: `end_call` has no handle (room_controller-1)
/// and a retried `join_room` fails with `CallAlreadyActive`.
///
/// Interleaving forced by this test:
/// 1. `join_room` runs on a spawned task; it acquires the slot, installs the
///    admission, and blocks inside `plan_room_capture` -> `host.input_sample_rate` on the
///    `InputSampleRateGate` (observed through `DeviceSelectionProbe`, first hit).
/// 2. The task is aborted while parked; the gate is released. The same poll runs
///    `plan_room_capture` to completion and spawns the controller before it first
///    returns `Pending` at `ready_receiver`, where the runtime drops the future.
/// 3. The orphaned controller runs `setup_input` and parks in `host.open_input` on
///    the `InputOpenGate`. The test waits for that entry as a positive condition,
///    so the orphan is deterministically inside its input setup and holding the
///    slot while the user acts. Without this gate the mock input open finishes
///    in microseconds and the assertions race the orphan's cleanup (the original
///    flake: the test failed under load and passed on an idle machine).
/// 4. The user calls `end_call()` and retries `join_room` while the orphan is
///    parked.
/// 5. The gate is released and the test bound-waits for the slot to become idle,
///    showing the leak is bounded by the orphan's `setup_input`.
///
/// Fails on current code at `"a dropped pre-spawn join_room must release the
/// RoomCall slot"`: the slot is still `RoomCall` after `end_call`, and the retry
/// returns `CallAlreadyActive` (the second assertion). The window is bounded by
/// the orphan's `setup_input` duration, which on a real device is the input
/// open time. A permanent leak is not reachable through the public API because
/// the pre-spawn window has no externally reachable yield point.
///
/// On a fixed build the dropped join tears the controller down before it opens
/// the input: the slot is idle without any input open, the retry succeeds and
/// the test passes.
///
/// Fix direction: run the controller with a cancellation token owned by a Drop
/// guard in `join_room_with_operation` (or make the controller treat a dropped
/// `ready_receiver`/`publication_sender` as teardown before `setup_input`), so a
/// dropped join tears its orphan down immediately instead of after input setup.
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

    // Step 1: join_room parks inside plan_room_capture (pre-spawn) on the gate.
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

    // Step 2: abort the join while it is parked; releasing the gate lets the
    // poll finish plan_room_capture, spawn the controller and then get dropped at
    // ready_receiver, leaving the controller orphaned.
    join_task.abort();
    setup_gate.release();
    let aborted = join_task
        .await
        .expect_err("aborted join task must not complete");

    // Step 3: positive convergence. The orphan runs setup_input and parks in
    // open_input on the input gate, still owning the slot. (A fixed build
    // releases the slot without ever opening the input; the gate is then
    // opened so the retry's own controller is not held.)
    let orphan_parked_in_input_open = input_open_gate.wait_entered_or_slot_idle(&client).await;
    let slot_after_abort = call_slot(&client);
    let room_after_abort = client.telepathy.current_room_generation().await;
    if slot_after_abort.state == CallSlotState::Idle {
        input_open_gate.release();
    }

    // Step 4: the user hangs up (nothing visible to end) and retries the join
    // while the orphan is parked.
    let end_call = timeout(ORPHAN_STEP_BOUND, client.telepathy.end_call()).await;
    let retry = match timeout(ORPHAN_STEP_BOUND, client.telepathy.join_room(vec![])).await {
        Ok(Ok(_)) => "ok".to_string(),
        Ok(Err(error)) => format!("error: {error}"),
        Err(elapsed) => format!("timed out: {elapsed}"),
    };
    let slot_after_retry = call_slot(&client);

    // Step 5: release the orphan and bound-wait for the slot: the leak is
    // bounded by the orphan's setup_input. Skipped when the retry succeeded,
    // because then the retry's own controller legitimately owns the slot.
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

/// Finding room_controller-3 (post-spawn variant): shutdown never returns while
/// a room controller is parked inside setup_input.
///
/// Mechanism: TelepathyHandle::shutdown cancels the manager and resets the
/// sessions, then awaits the manager and every room controller. The manager
/// teardown takes room_state, which is still None because the join has not
/// published yet. The controller's only teardown signals are end_sessions,
/// operation and end_call; shutdown fires none of them for a controller that
/// has not published, so nothing ever cancels it. Once its setup_input returns
/// the ready send succeeds (the join is still waiting), the join publishes a
/// RoomState after shutdown began, the controller delivers Waiting and runs
/// until the user hangs up, and shutdown stays blocked on its handle.
///
/// Interleaving forced by this test (every step is gated on an observed
/// condition):
/// 1. join_room runs on a spawned task and parks inside plan_room_capture on the
///    InputSampleRateGate (observed through DeviceSelectionProbe).
/// 2. The gate is released; the same poll spawns the controller and parks the
///    join at ready_receiver.
/// 3. The controller runs setup_input and parks in host.open_input on the
///    InputOpenGate. The test waits for that entry as a positive condition,
///    with the slot owned and no RoomState published.
/// 4. The user calls shutdown() on a second task while the controller is
///    parked. The test waits until the manager task has exited, so teardown has
///    taken room_state (None) and shutdown is blocked on the controller, and
///    only then releases the input gate.
///
/// Fails on current code at "shutdown must return while a room controller is
/// parked in setup_input": a RoomState is published although shutdown has
/// begun, and shutdown is still pending when the bound elapses.
///
/// Fix direction: join_room_with_operation must select on stop_manager at
/// every pre-publication await, and the controller must treat stop_manager as
/// a teardown signal (cancel setup_input, fail the ready handshake, release
/// the slot), so shutdown can join it promptly.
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

    // Step 1: the join parks inside plan_room_capture (pre-spawn) on the gate.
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

    // Step 2: let the poll spawn the controller; the join parks at
    // ready_receiver.
    setup_gate.release();

    // Step 3: the controller parks inside setup_input -> open_input.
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

    // Step 4: the user shuts down while the controller is parked, then the
    // input open completes.
    let shutdown_task = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.telepathy.shutdown().await })
    };
    // Positive signal that the manager part of the shutdown has finished:
    // the manager task exits only after closing the endpoint, which
    // is after the teardown took room_state (still None here). Only then may
    // the input open complete; otherwise the controller can publish before
    // the teardown runs and the result depends on scheduling.
    timeout(ORPHAN_STEP_BOUND, client.telepathy.wait_for_manager_exit())
        .await
        .expect("the manager must exit before the input gate opens");
    input_open_gate.release();

    // Positive convergence first: the join either publishes a room and
    // returns, or is torn down by the shutdown.
    let join_outcome = match timeout(ORPHAN_STEP_BOUND, join_task).await {
        Err(_) => "still pending".to_string(),
        Ok(Err(join_error)) => format!("join task failed: {join_error}"),
        Ok(Ok(Ok(_))) => "Ok: the join completed".to_string(),
        Ok(Ok(Err(error))) => format!("Err: {error}"),
    };
    let room_after_shutdown = client.telepathy.current_room_generation().await;
    let shutdown_finished = timeout(ORPHAN_STEP_BOUND, shutdown_task).await.is_ok();

    // Settle: on the current code a room was published after shutdown began;
    // hang up so the controller exits and the blocked shutdown can finish.
    let _ = timeout(ORPHAN_STEP_BOUND, client.telepathy.end_call()).await;
    let _ = timeout(ORPHAN_STEP_BOUND, client.telepathy.shutdown()).await;

    assert!(
        shutdown_finished,
        "BUG room_controller-3: shutdown() never returned while a room controller was parked in setup_input; \
         join outcome: {join_outcome}; room generation after shutdown began: {room_after_shutdown:?}; \
         slot while parked: {slot_while_parked:?}"
    );
}

/// Finding room_controller-3 (pre-spawn variant): a join still inside
/// `plan_room_capture` when `shutdown()` runs must not spawn a controller or publish a
/// room afterwards.
///
/// Mechanism: the join has claimed the `RoomCall` slot but has neither spawned
/// its controller nor published `RoomState`, so the manager teardown finds no
/// room and `shutdown()` finds no controller handle to wait for; it returns.
/// Nothing tells the join that the backend stopped, so once `plan_room_capture` returns
/// it spawns a controller, opens the input device and publishes a room that no
/// manager will ever reconcile or tear down.
///
/// Interleaving forced by this test (every step is gated on an observed
/// condition):
/// 1. join_room runs on a spawned task and parks inside plan_room_capture on the
///    InputSampleRateGate (observed through DeviceSelectionProbe), owning the
///    slot with no RoomState.
/// 2. shutdown() runs to completion while the join is parked.
/// 3. Both gates are released and the join is awaited.
///
/// The join must then return without publishing a room, without opening the
/// input device, and with the slot released.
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

    // Step 1: the join parks inside plan_room_capture, before any controller exists.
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

    // Step 2: shutdown has nothing to wait for yet and completes.
    let shutdown_task = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.telepathy.shutdown().await })
    };
    let shutdown_finished = timeout(ORPHAN_STEP_BOUND, shutdown_task).await.is_ok();

    // Step 3: the device query returns; the join resumes after shutdown.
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
            .set_identity(&key.to_bytes(), Vec::new())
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

/// ROOMX-03: a member's session is replaced while the speaker for it opens. The host
/// parks `open_output` until then, as a device that is slow to open does. The new
/// session has not joined, so the room must not show the member as present.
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

/// A member that leaves the room and rejoins it on the same session gets a new leg on
/// the same connection. The leg it left reports its end once the room has taken it
/// out, and that report must not end the new leg. Here the listener's room is opening
/// a speaker for a third member while the member leaves and rejoins, so the rejoin
/// already waits when the room takes the old leg out.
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
