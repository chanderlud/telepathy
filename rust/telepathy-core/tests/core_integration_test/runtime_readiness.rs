use super::common::{
    DEFAULT_SAMPLE_RATE, ManagerActiveGate, ManagerLifecycle, ManagerStartingGate,
    SessionStatusProbe, construct_mock_callbacks, init_test_tracing, shared_address_lookup,
    shared_relay_map, start_ready_manager,
};
use iroh::SecretKey;
use std::future::poll_fn;
use std::net::UdpSocket;
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::internal::error::{Error, ErrorKind};
use telepathy_core::internal::runtime::PreparedIdentitySwitch;
use telepathy_core::overlay::Overlay;
use telepathy_core::types::{
    CallState, CodecConfig, Contact, NetworkConfig, ScreenshareConfig, SessionStatus,
};
use tokio::time::{Duration, timeout};

type MockHandle = TelepathyHandle<
    telepathy_core::internal::callbacks::MockCoreCallbacks,
    MockAudioHost<MockAudioInput, MockAudioOutput>,
>;

fn mock_handle(network_config: &NetworkConfig, lifecycle: ManagerLifecycle) -> MockHandle {
    mock_handle_with_status_probe(network_config, lifecycle, None)
}

fn mock_handle_with_status_probe(
    network_config: &NetworkConfig,
    lifecycle: ManagerLifecycle,
    session_status_probe: Option<SessionStatusProbe>,
) -> MockHandle {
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
        session_status_probe,
    );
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
        callbacks,
    )
}

fn runtime_config(listen_port: u16) -> NetworkConfig {
    NetworkConfig::mock(
        listen_port,
        shared_relay_map(),
        None,
        None,
        None,
        Some(shared_address_lookup().clone()),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn fresh_handle_rejects_all_runtime_dependent_starts() {
    init_test_tracing();
    let network_config = NetworkConfig::mock(
        0,
        shared_relay_map(),
        None,
        None,
        None,
        Some(shared_address_lookup().clone()),
    );
    let callbacks = construct_mock_callbacks(
        Vec::new(),
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
        Arc::new(Mutex::new(Vec::<CallState>::new())),
        None,
        ManagerLifecycle::Restartable,
        None,
        None,
        None,
        None,
    );
    let handle: MockHandle = TelepathyHandle::new(
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        &network_config,
        &ScreenshareConfig::default(),
        &Overlay::default(),
        &CodecConfig::new(true, true, 5.0),
        callbacks,
    );
    let contact = match Contact::new(
        "unapplied runtime".to_string(),
        SecretKey::generate().public().to_string(),
    ) {
        Ok(contact) => contact,
        Err(error) => panic!("contact construction failed: {}", error.message),
    };

    for result in [
        handle.try_start_session(&contact).await,
        handle.start_call(&contact).await,
        handle.join_room(Vec::new()).await,
        handle.audio_test().await,
    ] {
        match result {
            Err(error) => assert_eq!(
                error.to_string(),
                "Runtime configuration has not been applied by the session manager"
            ),
            Ok(()) => panic!("fresh handle accepted an operation before runtime application"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_manager_returns_setup_failure_when_endpoint_cannot_bind() {
    init_test_tracing();
    let occupied_socket = match UdpSocket::bind("0.0.0.0:0") {
        Ok(socket) => socket,
        Err(error) => panic!("failed to reserve UDP port: {error}"),
    };
    let port = match occupied_socket.local_addr() {
        Ok(address) => address.port(),
        Err(error) => panic!("failed to inspect reserved UDP port: {error}"),
    };
    let mut handle = mock_handle(&runtime_config(port), ManagerLifecycle::Restartable);
    let identity = SecretKey::generate();

    match handle.set_identity(&identity.to_bytes()).await {
        Ok(()) => {}
        Err(error) => panic!("failed to install test identity: {error}"),
    }
    handle.start_manager().await;

    let error = match timeout(Duration::from_secs(2), handle.restart_manager()).await {
        Ok(Err(error)) => error,
        Ok(Ok(())) => panic!("restart manager succeeded despite occupied endpoint port"),
        Err(_) => panic!("restart manager did not return setup failure"),
    };
    assert_eq!(
        error.to_string(),
        "Session manager setup failed before the runtime configuration was applied"
    );

    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn start_manager_and_waits_for_runtime_application() {
    init_test_tracing();
    let gate = ManagerStartingGate::new();
    let mut handle = mock_handle(
        &runtime_config(0),
        ManagerLifecycle::StartingGate(gate.clone()),
    );
    let identity = SecretKey::generate();

    match handle.set_identity(&identity.to_bytes()).await {
        Ok(()) => {}
        Err(error) => panic!("failed to install test identity: {error}"),
    }

    let mut start = Box::pin(handle.start_manager_and_wait());
    let start_is_pending = poll_fn(|context| match start.as_mut().poll(context) {
        Poll::Pending => Poll::Ready(true),
        Poll::Ready(_) => Poll::Ready(false),
    })
    .await;
    assert!(
        start_is_pending,
        "start manager completed before manager setup was released"
    );

    gate.wait_started().await;
    gate.release();
    match timeout(Duration::from_secs(2), start).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => panic!("manager runtime did not apply: {error}"),
        Err(_) => panic!("start manager did not wait for runtime application"),
    }
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn blocked_active_callback_does_not_block_shutdown_after_runtime_is_ready() {
    init_test_tracing();
    let gate = ManagerActiveGate::new();
    let mut handle = mock_handle(
        &runtime_config(0),
        ManagerLifecycle::ActiveGate(gate.clone()),
    );
    let identity = SecretKey::generate();

    match handle.set_identity(&identity.to_bytes()).await {
        Ok(()) => {}
        Err(error) => panic!("failed to install test identity: {error}"),
    }

    match timeout(Duration::from_secs(2), handle.start_manager_and_wait()).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => panic!("manager runtime did not apply: {error}"),
        Err(_) => panic!("manager runtime did not become ready"),
    }
    gate.wait_active().await;

    match timeout(Duration::from_secs(2), handle.shutdown()).await {
        Ok(()) => {}
        Err(_) => panic!("blocked Active callback prevented manager shutdown"),
    }
    gate.release();
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_manager_returns_superseded_when_identity_changes_before_setup() {
    init_test_tracing();
    let gate = ManagerStartingGate::new();
    let mut handle = mock_handle(
        &runtime_config(0),
        ManagerLifecycle::StartingGate(gate.clone()),
    );
    let identity = SecretKey::generate();

    match handle.set_identity(&identity.to_bytes()).await {
        Ok(()) => {}
        Err(error) => panic!("failed to install test identity: {error}"),
    }
    handle.start_manager().await;
    gate.wait_started().await;

    let mut restart = Box::pin(handle.restart_manager());
    let restart_is_pending = poll_fn(|context| match restart.as_mut().poll(context) {
        Poll::Pending => Poll::Ready(true),
        Poll::Ready(_) => Poll::Ready(false),
    })
    .await;
    assert!(
        restart_is_pending,
        "restart completed before manager setup was released"
    );

    let replacement_identity = SecretKey::generate();
    match handle.set_identity(&replacement_identity.to_bytes()).await {
        Ok(()) => {}
        Err(error) => panic!("failed to supersede test identity: {error}"),
    }

    let error = match timeout(Duration::from_secs(2), &mut restart).await {
        Ok(Err(error)) => error,
        Ok(Ok(())) => panic!("superseded restart completed successfully"),
        Err(_) => panic!("superseded restart did not return"),
    };
    assert_eq!(
        error.to_string(),
        "Runtime configuration was superseded before the session manager applied it"
    );

    gate.release();
    match timeout(Duration::from_secs(2), handle.restart_manager()).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => panic!("latest runtime did not apply: {error}"),
        Err(_) => panic!("latest runtime did not apply"),
    }
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_manager_returns_stopped_when_shutdown_interrupts_setup() {
    init_test_tracing();
    let gate = ManagerStartingGate::new();
    let mut handle = mock_handle(
        &runtime_config(0),
        ManagerLifecycle::StartingGate(gate.clone()),
    );
    let identity = SecretKey::generate();

    match handle.set_identity(&identity.to_bytes()).await {
        Ok(()) => {}
        Err(error) => panic!("failed to install test identity: {error}"),
    }
    handle.start_manager().await;
    gate.wait_started().await;

    let mut restart = Box::pin(handle.restart_manager());
    let restart_is_pending = poll_fn(|context| match restart.as_mut().poll(context) {
        Poll::Pending => Poll::Ready(true),
        Poll::Ready(_) => Poll::Ready(false),
    })
    .await;
    assert!(restart_is_pending, "restart completed before shutdown");

    // The restart cancels the gated first setup; the manager loops back into
    // setup for the new revision and parks on the still-closed gate again.
    if timeout(Duration::from_secs(2), gate.wait_entries(2))
        .await
        .is_err()
    {
        panic!("restarted manager setup did not reach the starting gate");
    }

    // Shutdown interrupts the gated setup instead of waiting for the
    // `Starting` callback, so it must finish while the gate stays closed.
    if timeout(Duration::from_secs(5), handle.shutdown())
        .await
        .is_err()
    {
        panic!("shutdown waited on the gated manager setup instead of interrupting it");
    }

    let error = match timeout(Duration::from_secs(2), restart).await {
        Ok(Err(error)) => error,
        Ok(Ok(())) => panic!("restart completed successfully after shutdown"),
        Err(_) => panic!("restart did not return after shutdown"),
    };
    assert_eq!(
        error.to_string(),
        "Session manager stopped before the runtime configuration was applied"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn prepared_token_commits_origin_runtime_after_origin_revision_applies() {
    init_test_tracing();
    let gate = ManagerStartingGate::new();
    let mut handle = mock_handle(
        &runtime_config(0),
        ManagerLifecycle::StartingGate(gate.clone()),
    );
    let initial_identity = SecretKey::generate();
    let target_identity = SecretKey::generate();

    match handle.set_identity(&initial_identity.to_bytes()).await {
        Ok(()) => {}
        Err(error) => panic!("failed to install initial identity: {error}"),
    }
    handle.start_manager().await;
    gate.wait_started().await;

    let prepared = match handle
        .prepare_identity_switch(target_identity.to_bytes(), Vec::new())
        .await
    {
        Ok(prepared) => prepared,
        Err(error) => panic!("failed to prepare identity switch: {error}"),
    };
    let mut commit = Box::pin(prepared.commit());
    let commit_is_pending = poll_fn(|context| match commit.as_mut().poll(context) {
        Poll::Pending => Poll::Ready(true),
        Poll::Ready(_) => Poll::Ready(false),
    })
    .await;
    assert!(
        commit_is_pending,
        "prepared token committed before its origin runtime revision applied"
    );

    gate.release();
    match timeout(Duration::from_secs(2), commit).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => panic!("origin runtime did not apply: {error}"),
        Err(_) => panic!("prepared token did not wait for origin runtime application"),
    }
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn try_start_session_waits_for_runtime_then_dials() {
    init_test_tracing();
    let gate = ManagerStartingGate::new();
    let mut handle = mock_handle(
        &runtime_config(0),
        ManagerLifecycle::StartingGate(gate.clone()),
    );
    let identity = SecretKey::generate();

    match handle.set_identity(&identity.to_bytes()).await {
        Ok(()) => {}
        Err(error) => panic!("failed to install test identity: {error}"),
    }
    handle.start_manager().await;
    gate.wait_started().await;

    let contact = match Contact::new(
        "gated peer".to_string(),
        SecretKey::generate().public().to_string(),
    ) {
        Ok(contact) => contact,
        Err(error) => panic!("contact construction failed: {}", error.message),
    };

    let mut start_session = Box::pin(handle.try_start_session(&contact));
    let session_is_pending = poll_fn(|context| match start_session.as_mut().poll(context) {
        Poll::Pending => Poll::Ready(true),
        Poll::Ready(_) => Poll::Ready(false),
    })
    .await;
    assert!(
        session_is_pending,
        "try_start_session completed before manager setup was released"
    );

    gate.release();
    match timeout(Duration::from_secs(5), start_session).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => panic!("try_start_session failed after gate release: {error}"),
        Err(_) => panic!("try_start_session did not complete after gate release"),
    }
    handle.shutdown().await;
}

const TEST_TIMEOUT: Duration = Duration::from_secs(10);

fn new_contact(nickname: impl Into<String>) -> Contact {
    Contact::new(nickname.into(), SecretKey::generate().public().to_string())
        .unwrap_or_else(|error| panic!("contact construction failed: {}", error.message))
}

async fn assert_pending(mut future: Pin<&mut impl Future>, reason: &str) {
    let pending = tokio::task::unconstrained(poll_fn(|cx| {
        Poll::Ready(future.as_mut().poll(cx).is_pending())
    }))
    .await;
    assert!(pending, "{reason}");
}

async fn stalled_starting_manager() -> (MockHandle, ManagerStartingGate) {
    let gate = ManagerStartingGate::new();
    let mut handle = mock_handle(
        &runtime_config(0),
        ManagerLifecycle::StartingGate(gate.clone()),
    );
    handle
        .set_identity(&SecretKey::generate().to_bytes())
        .await
        .expect("install initial identity");
    handle.start_manager().await;
    timeout(TEST_TIMEOUT, gate.wait_started())
        .await
        .expect("manager did not enter Starting");
    (handle, gate)
}

async fn prepare_replacement(handle: &MockHandle) -> PreparedIdentitySwitch {
    timeout(
        TEST_TIMEOUT,
        handle.prepare_identity_switch(SecretKey::generate().to_bytes(), Vec::new()),
    )
    .await
    .expect("prepare must finish while the session start is still blocked")
    .expect("prepare replacement identity")
}

async fn assert_old_contacts_absent(handle: &mut MockHandle, contacts: &[Contact]) {
    let sessions = handle.inner.session_states.clone();
    let session_guard = timeout(TEST_TIMEOUT, sessions.write())
        .await
        .expect("acquire session-map barrier for contact removal");

    // stop_session updates the desired contacts before touching the session map.
    // Removing a retained contact would replace the desired revision. The
    // manager cannot apply another revision while this write guard is held.
    for contact in contacts {
        let mut stop = Box::pin(handle.stop_session(contact));
        assert_pending(
            stop.as_mut(),
            "contact removal should reach the map barrier",
        )
        .await;
    }

    let mut readiness = Box::pin(handle.start_manager_and_wait());
    match poll_fn(|cx| Poll::Ready(readiness.as_mut().poll(cx))).await {
        Poll::Ready(result) => result.expect("replacement runtime should still be ready"),
        Poll::Pending => panic!("removing old contacts invalidated the replacement runtime"),
    }
    drop(session_guard);
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_prepare_resumes_session_start_stalled_in_starting() {
    init_test_tracing();
    let (handle, gate) = stalled_starting_manager().await;
    let contact = new_contact("Zoë Bennett");
    let mut start = Box::pin(handle.try_start_session(&contact));
    assert_pending(start.as_mut(), "start should wait for readiness").await;

    let second = new_contact("Priya Shah");
    let mut concurrent = Box::pin(handle.try_start_session(&second));
    assert_pending(concurrent.as_mut(), "both starts should wait for readiness").await;
    let prepared = prepare_replacement(&handle).await;
    gate.release();

    // The call to an unrelated peer reaches the session lookup only once the
    // original runtime is ready. It does not submit a session start.
    let unrelated = new_contact("Marisol Vega");
    let error = timeout(TEST_TIMEOUT, handle.start_call(&unrelated))
        .await
        .expect("original runtime should become ready with a prepared switch")
        .expect_err("unrelated peer has no session");
    assert_eq!(
        error.to_string(),
        Error::from(ErrorKind::NoSessionForContact).to_string()
    );
    assert_pending(start.as_mut(), "prepared switch should still hold the gate").await;

    assert_pending(
        concurrent.as_mut(),
        "the second start must also wait for the gate",
    )
    .await;
    drop(prepared);
    timeout(TEST_TIMEOUT, async { tokio::try_join!(start, concurrent) })
        .await
        .expect("start did not resume after dropping the prepared switch")
        .expect("submit the original session start");
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn committing_prepare_supersedes_session_start_stalled_in_starting() {
    init_test_tracing();
    let (mut handle, gate) = stalled_starting_manager().await;
    let contact = new_contact("Zoë Bennett");
    let mut start = Box::pin(handle.try_start_session(&contact));
    assert_pending(start.as_mut(), "start should wait for readiness").await;

    let prepared = prepare_replacement(&handle).await;
    let second = new_contact("Priya Shah");
    let mut behind_gate = Box::pin(handle.try_start_session(&second));
    assert_pending(behind_gate.as_mut(), "prepare should hold the session gate").await;
    let mut commit = Box::pin(prepared.commit());
    assert_pending(
        commit.as_mut(),
        "commit should wait for replacement readiness",
    )
    .await;
    // Neither stale request should depend on the new endpoint becoming ready.
    assert_superseded_start(start).await;
    assert_superseded_start(behind_gate).await;
    gate.release();
    timeout(TEST_TIMEOUT, commit)
        .await
        .expect("commit did not finish after releasing Starting")
        .expect("apply replacement runtime");
    assert_old_contacts_absent(&mut handle, &[contact, second]).await;
    handle.shutdown().await;
}

async fn assert_superseded_start(start: impl Future<Output = Result<(), Error>>) {
    let error = timeout(TEST_TIMEOUT, start)
        .await
        .expect("stale session start did not settle")
        .expect_err("stale session start was accepted");
    assert_eq!(
        error.to_string(),
        Error::from(ErrorKind::RuntimeSuperseded).to_string()
    );
}

async fn fill_start_queue(handle: &MockHandle) -> Vec<Contact> {
    const START_QUEUE_CAPACITY: usize = 8;

    let contacts: Vec<_> = (1..=START_QUEUE_CAPACITY + 1)
        .map(|index| new_contact(format!("Rivera family peer {index}")))
        .collect();
    // With the map write-locked, the manager can dequeue one request before
    // parking on its session-map read. The other eight occupy the queue.
    timeout(TEST_TIMEOUT, async {
        for contact in &contacts {
            handle
                .try_start_session(contact)
                .await
                .expect("submit a start to fill the queue");
        }
    })
    .await
    .expect("manager did not take the first request while filling the start queue");
    contacts
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_prepare_resumes_session_start_stalled_on_full_queue() {
    init_test_tracing();
    let status = SessionStatusProbe::default();
    let mut handle = mock_handle_with_status_probe(
        &runtime_config(0),
        ManagerLifecycle::Restartable,
        Some(status.clone()),
    );
    timeout(
        TEST_TIMEOUT,
        start_ready_manager(&mut handle, &SecretKey::generate()),
    )
    .await
    .expect("initial runtime did not become ready");

    let map_guard = timeout(TEST_TIMEOUT, handle.inner.session_states.write())
        .await
        .expect("acquire session-map barrier");
    let queued = fill_start_queue(&handle).await;
    let contact = new_contact("Noor Haddad");
    let mut start = Box::pin(handle.try_start_session(&contact));
    assert_pending(
        start.as_mut(),
        "the tenth start should wait for queue space",
    )
    .await;

    let prepared = prepare_replacement(&handle).await;
    status.park_connecting();
    drop(map_guard);
    // Once the second request starts dialing, its dequeue has freed capacity.
    timeout(
        TEST_TIMEOUT,
        status.wait_for(queued[1].peer_id.as_bytes(), SessionStatus::Connecting),
    )
    .await
    .expect("manager did not free start queue capacity");
    assert_pending(start.as_mut(), "prepared switch should still hold the gate").await;

    drop(prepared);
    timeout(TEST_TIMEOUT, start)
        .await
        .expect("start did not resume after dropping the prepared switch")
        .expect("submit the original session start");
    status.release_connecting();
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn committing_prepare_supersedes_session_start_stalled_on_full_queue() {
    init_test_tracing();
    let mut handle = mock_handle(&runtime_config(0), ManagerLifecycle::Restartable);
    timeout(
        TEST_TIMEOUT,
        start_ready_manager(&mut handle, &SecretKey::generate()),
    )
    .await
    .expect("initial runtime did not become ready");

    let map_guard = timeout(TEST_TIMEOUT, handle.inner.session_states.write())
        .await
        .expect("acquire session-map barrier");
    let mut old_contacts = fill_start_queue(&handle).await;
    let contact = new_contact("Noor Haddad");
    let mut start = Box::pin(handle.try_start_session(&contact));
    assert_pending(
        start.as_mut(),
        "the tenth start should wait for queue space",
    )
    .await;

    let prepared = prepare_replacement(&handle).await;
    let mut commit = Box::pin(prepared.commit());
    assert_pending(
        commit.as_mut(),
        "commit should wait for replacement readiness",
    )
    .await;
    drop(map_guard);

    assert_superseded_start(start).await;
    timeout(TEST_TIMEOUT, commit)
        .await
        .expect("commit did not finish after releasing the session map")
        .expect("apply replacement runtime");
    old_contacts.push(contact);
    assert_old_contacts_absent(&mut handle, &old_contacts).await;
    handle.shutdown().await;
}
