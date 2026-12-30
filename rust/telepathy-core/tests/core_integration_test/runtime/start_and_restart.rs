//! The findings are in docs/findings/2026-12-18-network-race-audit/runtime.md.
use crate::common::{
    CallbackSpec, ManagerLifecycle, RecordingTelepathyHandle, SessionStatusProbe,
    in_process_network_config, init_test_tracing, shared_address_lookup, shared_relay_map,
    unstarted_handle,
};
use crate::scripted_peer::{SESSION_ALPN, bind_scripted_peer};
use crate::signals::Gate;
use iroh::endpoint::presets;
use iroh::{Endpoint, RelayMode, SecretKey};
use std::future::poll_fn;
use std::pin::Pin;
use std::task::Poll;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::error::{Error, ErrorKind};
use telepathy_core::internal::runtime::PreparedIdentitySwitch;
use telepathy_core::types::NetworkConfig;
use tokio::time::{Duration, Instant, timeout};
use tokio_util::sync::CancellationToken;

const TEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Bounded negative poll: a hang surfaces as this timeout instead of nextest's.
const HANG_BOUND: Duration = Duration::from_secs(2);

type MockHost = MockAudioHost<MockAudioInput, MockAudioOutput>;
type RecordingHandle = RecordingTelepathyHandle<MockHost>;

fn runtime_config() -> NetworkConfig {
    in_process_network_config(0, shared_relay_map())
}

fn mock_handle(lifecycle: ManagerLifecycle) -> RecordingHandle {
    mock_handle_with_config(&runtime_config(), lifecycle)
}

fn mock_handle_with_config(
    network_config: &NetworkConfig,
    lifecycle: ManagerLifecycle,
) -> RecordingHandle {
    unstarted_handle(
        network_config,
        CallbackSpec {
            lifecycle,
            ..Default::default()
        },
        SessionStatusProbe::default(),
    )
}

async fn assert_pending(mut future: Pin<&mut impl Future>, reason: &str) {
    let pending = tokio::task::unconstrained(poll_fn(|cx| {
        Poll::Ready(future.as_mut().poll(cx).is_pending())
    }))
    .await;
    assert!(pending, "{reason}");
}

#[tokio::test(flavor = "multi_thread")]
async fn race_audit_runtime_restart_manager_never_returns_without_a_started_manager() {
    init_test_tracing();
    let handle = mock_handle(ManagerLifecycle::Restartable);
    handle
        .set_identity(&SecretKey::generate().to_bytes(), Vec::new(), Vec::new())
        .await
        .expect("install identity without starting the manager");

    let mut restart = Box::pin(handle.restart_manager());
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

/// The clock is paused, so the test does not wait out the readiness deadline. The
/// shared relay needs a second runtime thread to start, so this uses no relay.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn race_audit_runtime_start_manager_and_wait_times_out_during_setup() {
    init_test_tracing();
    let gate = Gate::default();
    let handle = mock_handle_with_config(
        &NetworkConfig::default(),
        ManagerLifecycle::StartingGate(gate.clone()),
    );
    handle
        .set_identity(&SecretKey::generate().to_bytes(), Vec::new(), Vec::new())
        .await
        .expect("install identity");

    let started_at = Instant::now();
    let mut start = Box::pin(handle.start_manager_and_wait());
    assert_pending(start.as_mut(), "start must wait for manager setup").await;
    timeout(TEST_TIMEOUT, gate.wait_entered())
        .await
        .expect("manager did not enter Starting");

    let readiness_bound = Duration::from_secs(30);
    tokio::time::advance(readiness_bound).await;
    let outcome = timeout(HANG_BOUND, start).await;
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

/// A start that observes its cancellation before the handoff is a successful no-op, even if
/// the call slot was claimed meanwhile.
#[tokio::test(flavor = "multi_thread")]
async fn race_audit_runtime_cancelled_join_reports_call_already_active_after_readiness_wait() {
    init_test_tracing();
    let gate = Gate::default();
    let handle = mock_handle(ManagerLifecycle::StartingGate(gate.clone()));
    handle
        .set_identity(&SecretKey::generate().to_bytes(), Vec::new(), Vec::new())
        .await
        .expect("install identity");
    handle.start_manager().await;
    timeout(TEST_TIMEOUT, gate.wait_entered())
        .await
        .expect("manager did not enter Starting");

    let member = SecretKey::generate().public().to_string();
    let operation = CancellationToken::new();
    let mut join = Box::pin(handle.join_room_with_operation(vec![member], &operation));
    assert_pending(join.as_mut(), "the join must wait for readiness").await;

    // Another owner claims the call slot while the join is parked on readiness.
    let prepared: PreparedIdentitySwitch = timeout(
        TEST_TIMEOUT,
        handle.prepare_identity_switch(SecretKey::generate().to_bytes(), Vec::new(), Vec::new()),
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
        Ok(None) => {}
        Ok(Some(call_id)) => panic!("runtime-2: the cancelled join took the slot as {call_id}"),
        Err(error) => panic!(
            "runtime-2: join_room_with_operation reported {error} after its operation was \
             cancelled during the readiness wait; expected Ok(None) because a start that observes \
             cancellation before handoff is a no-op"
        ),
    }
    let slot = handle.call_slot().snapshot();
    assert_eq!(
        slot.state,
        telepathy_core::internal::call::slot::CallSlotState::Idle,
        "runtime-2: the slot must be Idle once the prepared switch and the cancelled join are gone"
    );
}

/// The operating system can give the port from before the restart to anyone. A peer sends its
/// first packet to every address it finds, and follows whoever answers first.
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_that_looks_the_app_up_after_a_restart_finds_only_its_new_address() {
    init_test_tracing();
    let key = SecretKey::generate();
    let app_id = key.public();
    let app = mock_handle(ManagerLifecycle::Restartable);
    app.set_identity(&key.to_bytes(), Vec::new(), Vec::new())
        .await
        .unwrap();
    app.start_manager_and_wait().await.unwrap();
    let addresses = || {
        let found = shared_address_lookup().get_endpoint_info(app_id).unwrap();
        found.ip_addrs().copied().collect::<Vec<_>>()
    };
    let before = addresses();
    app.restart_manager().await.unwrap();

    let stranger = Endpoint::builder(presets::Minimal)
        .alpns(vec![SESSION_ALPN.to_vec()])
        .relay_mode(RelayMode::Disabled)
        .clear_ip_transports()
        .bind_addr(before[0])
        .unwrap()
        .bind()
        .await
        .unwrap();
    let answering = tokio::spawn(async move {
        while let Some(incoming) = stranger.accept().await {
            _ = incoming.accept().unwrap().await;
        }
    });
    let peer = bind_scripted_peer(shared_relay_map(), SecretKey::generate()).await;
    let connected = timeout(TEST_TIMEOUT, peer.connect(app_id, SESSION_ALPN)).await;

    let after = addresses();
    answering.abort();
    app.shutdown().await;
    connected.expect("the peer follows the stranger").unwrap();
    assert_eq!(after.len(), 1, "{after:?}");
    assert_ne!(after, before);
}
