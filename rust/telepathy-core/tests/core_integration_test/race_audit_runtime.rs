//! Reproductions for the 2026-12-18 network race audit, scope `runtime`
//! (`internal/runtime/` and the `TelepathyHandle` facade). Each test fails on
//! the code it was written against and names its finding ID in the assertion.
use super::common::{
    DEFAULT_SAMPLE_RATE, ManagerLifecycle, ManagerStartingGate, construct_mock_callbacks,
    init_test_tracing, shared_address_lookup, shared_relay_map,
};
use iroh::SecretKey;
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::internal::callbacks::MockCoreCallbacks;
use telepathy_core::internal::error::{Error, ErrorKind};
use telepathy_core::internal::runtime::PreparedIdentitySwitch;
use telepathy_core::overlay::Overlay;
use telepathy_core::types::{CallState, CodecConfig, NetworkConfig, ScreenshareConfig};
use tokio::time::{Duration, Instant, timeout};
use tokio_util::sync::CancellationToken;

type MockHost = MockAudioHost<MockAudioInput, MockAudioOutput>;
type MockHandle = TelepathyHandle<MockCoreCallbacks, MockHost>;

const TEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Bounded negative poll: a hang surfaces as this timeout instead of nextest's.
const HANG_BOUND: Duration = Duration::from_secs(2);

fn runtime_config() -> NetworkConfig {
    NetworkConfig::mock(
        0,
        shared_relay_map(),
        None,
        None,
        None,
        Some(shared_address_lookup().clone()),
    )
}

fn mock_handle(lifecycle: ManagerLifecycle) -> MockHandle {
    let callbacks = construct_mock_callbacks(
        Vec::new(),
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
        Arc::new(Mutex::new(Vec::<CallState>::new())),
        None,
        lifecycle,
        None,
        None,
        None,
        None,
    );
    TelepathyHandle::new(
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        &runtime_config(),
        &ScreenshareConfig::default(),
        &Overlay::default(),
        &CodecConfig::new(true, true, 5.0),
        callbacks,
    )
}

async fn assert_pending(mut future: Pin<&mut impl Future>, reason: &str) {
    let pending = tokio::task::unconstrained(poll_fn(|cx| {
        Poll::Ready(future.as_mut().poll(cx).is_pending())
    }))
    .await;
    assert!(pending, "{reason}");
}

/// runtime-1: `restart_manager()` on a handle whose manager was never started
/// waits for a revision nothing will ever apply. The plan's boundary rule is
/// that a missing manager yields `RuntimeNotReady` (as `try_start_session`,
/// `start_call` and `join_room` already do); the restart path checks nothing.
#[tokio::test(flavor = "multi_thread")]
async fn race_audit_runtime_restart_manager_never_returns_without_a_started_manager() {
    init_test_tracing();
    let handle = mock_handle(ManagerLifecycle::Restartable);
    handle
        .set_identity(&SecretKey::generate().to_bytes())
        .await
        .expect("install identity without starting the manager");

    let mut restart = Box::pin(handle.restart_manager());
    // Bounded negative poll: on the current code the future stays pending for
    // the whole bound because no manager task exists to apply the revision.
    match timeout(HANG_BOUND, restart.as_mut()).await {
        Ok(Ok(())) => panic!(
            "runtime-1: restart_manager() reported success on a handle whose manager was never \
             started; expected RuntimeNotReady"
        ),
        Ok(Err(error))
            if error.to_string() == Error::from(ErrorKind::RuntimeNotReady).to_string() => {}
        Ok(Err(error)) => panic!(
            "runtime-1: restart_manager() without a started manager returned {error}; expected \
             RuntimeNotReady"
        ),
        Err(_) => panic!(
            "runtime-1: restart_manager() never returned on a handle whose manager was never \
             started (still pending after {HANG_BOUND:?}); expected Err(RuntimeNotReady) because no \
             manager exists to apply the requested revision"
        ),
    }
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn race_audit_runtime_start_manager_and_wait_times_out_during_setup() {
    init_test_tracing();
    let gate = ManagerStartingGate::new();
    let mut handle = mock_handle(ManagerLifecycle::StartingGate(gate.clone()));
    handle
        .set_identity(&SecretKey::generate().to_bytes())
        .await
        .expect("install identity");

    let started_at = Instant::now();
    let mut start = Box::pin(handle.start_manager_and_wait());
    assert_pending(start.as_mut(), "start must wait for manager setup").await;
    timeout(TEST_TIMEOUT, gate.wait_started())
        .await
        .expect("manager did not enter Starting");

    let readiness_bound = Duration::from_secs(30);
    let outcome = tokio::time::timeout_at(started_at + readiness_bound + HANG_BOUND, start).await;
    let elapsed = started_at.elapsed();
    handle.shutdown().await;

    let error = outcome
        .expect("BUG runtime-1: start_manager_and_wait exceeded its 30 s readiness bound")
        .expect_err("start_manager_and_wait must refuse while setup is still parked");
    assert_eq!(
        error.to_string(),
        Error::from(ErrorKind::RuntimeNotReady).to_string()
    );
    assert!(
        elapsed >= readiness_bound,
        "start returned after {elapsed:?}"
    );
}

/// runtime-2: a room join whose operation is cancelled while it waits for the
/// runtime to apply still proceeds into `begin_join`, which can fail with
/// `CallAlreadyActive` if the call slot was claimed meanwhile. The facade's own
/// contract (kept by `start_call_with_operation`) is that a start observing
/// cancellation before handoff is a successful no-op.
#[tokio::test(flavor = "multi_thread")]
async fn race_audit_runtime_cancelled_join_reports_call_already_active_after_readiness_wait() {
    init_test_tracing();
    let gate = ManagerStartingGate::new();
    let mut handle = mock_handle(ManagerLifecycle::StartingGate(gate.clone()));
    handle
        .set_identity(&SecretKey::generate().to_bytes())
        .await
        .expect("install identity");
    handle.start_manager().await;
    timeout(TEST_TIMEOUT, gate.wait_started())
        .await
        .expect("manager did not enter Starting");

    let member = SecretKey::generate().public().to_string();
    let operation = CancellationToken::new();
    let mut join = Box::pin(handle.join_room_with_operation(vec![member], &operation));
    assert_pending(join.as_mut(), "the join must wait for readiness").await;

    // Another owner claims the call slot while the join is parked on readiness.
    let prepared: PreparedIdentitySwitch = timeout(
        TEST_TIMEOUT,
        handle.prepare_identity_switch(SecretKey::generate().to_bytes(), Vec::new()),
    )
    .await
    .expect("prepare must not wait behind a join parked on readiness")
    .expect("claim the call slot with a prepared switch");

    operation.cancel();
    let outcome = timeout(TEST_TIMEOUT, join)
        .await
        .expect("a cancelled join must settle");
    drop(prepared);
    handle.shutdown().await;

    match outcome {
        Ok(()) => {}
        Err(error) => panic!(
            "runtime-2: join_room_with_operation reported {error} after its operation was \
             cancelled during the readiness wait; expected Ok(()) because a start that observes \
             cancellation before handoff is a no-op"
        ),
    }
    let slot = handle.call_slot().snapshot().expect("call slot snapshot");
    assert_eq!(
        slot.state,
        telepathy_core::internal::call::slot::CallSlotState::Idle,
        "runtime-2: the slot must be Idle once the prepared switch and the cancelled join are gone"
    );
}
