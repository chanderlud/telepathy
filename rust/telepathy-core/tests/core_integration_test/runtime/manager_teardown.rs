//! Race-hunt reproductions: manager_dials scope.
//! See docs/findings/2026-12-01-core-race-hunt/manager_dials.md

use crate::common::{
    CallbackSpec, ClientHarness, DEFAULT_SAMPLE_RATE, ManagerLifecycle, build_client_with,
    init_test_tracing, observe, shared_relay_map,
};
use crate::signals::Gate;
use iroh::{PublicKey, RelayMap, SecretKey};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::Contact;
use telepathy_core::types::{CodecConfig, ManagerState, SessionStatus};
use tokio::task::JoinHandle;
use tokio::time::sleep;

type Host = MockAudioHost<MockAudioInput, MockAudioOutput>;
type RecordingHandle = crate::common::RecordingTelepathyHandle<Host>;

/// A client whose manager is parked in its `Stopped` callback, which
/// `session_manager` emits immediately before it cancels the outbound connections.
async fn build_gated_client(
    relay_map: &RelayMap,
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    host: Host,
    stopped_gate: Gate,
) -> ClientHarness<Host> {
    let manager_state = observe(move |state| {
        let gate = stopped_gate.clone();
        Box::pin(async move {
            if matches!(state, ManagerState::Stopped) {
                gate.pass().await;
            }
        })
    });
    let spec = CallbackSpec {
        lifecycle: ManagerLifecycle::Restartable,
        manager_state: Some(manager_state),
        ..Default::default()
    };
    build_client_with(
        relay_map,
        identity,
        contacts,
        codec_config,
        host,
        Arc::default(),
        spec,
    )
    .await
}

/// The harness probes compare variant discriminants only, so the fields of the
/// Connected value are irrelevant; this is just a value of that variant.
fn connected_status() -> SessionStatus {
    SessionStatus::Connected {
        relayed: false,
        remote_address: String::new(),
    }
}

fn mock_host() -> Host {
    MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    )
}

async fn build_peer_client(
    relay_map: &RelayMap,
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
) -> Arc<RecordingHandle> {
    let client = build_client_with(
        relay_map,
        identity,
        contacts,
        codec_config,
        mock_host(),
        Arc::new(Mutex::new(Vec::new())),
        CallbackSpec {
            lifecycle: ManagerLifecycle::Restartable,
            ..Default::default()
        },
    )
    .await;
    Arc::clone(&client.telepathy)
}

/// Polls the authoritative session map until `peer` has a session.
async fn wait_until_session_installed(telepathy: &RecordingHandle, peer: &PublicKey) {
    loop {
        if telepathy.session(peer).await.is_some() {
            return;
        }
        sleep(Duration::from_millis(20)).await;
    }
}

fn spawn_restart(client: &Arc<ClientHarness<Host>>) -> JoinHandle<Result<(), String>> {
    let client = client.clone();
    tokio::spawn(async move {
        client
            .telepathy
            .restart_manager()
            .await
            .map_err(|error| error.to_string())
    })
}

/// Forces the manager_dials-1/-2 interleaving.
///
/// The gated client holds a live session with a helper peer before the dial or
/// accept task under test is parked. The manager teardown is then run up to its
/// manager_state(Stopped) delivery and released. The iteration cancels its
/// scope before it drains its directory, so the disappearance of the
/// pre-existing session for drained_peer is a positive, bounded signal that
/// the cancellation has already happened. Only then does release let the
/// parked task continue, so it resumes on a cancelled iteration.
///
/// Returns Ok(()) when restart completed before any session for peer
/// appeared (the task observed the teardown), Err(()) when a session was
/// installed while the restart was still pending.
async fn restart_with_parked_task_released_after_teardown(
    client: &Arc<ClientHarness<Host>>,
    peer: PublicKey,
    drained_peer: PublicKey,
    stopped_gate: Gate,
    restart: JoinHandle<Result<(), String>>,
    release: impl FnOnce(),
) -> Result<Result<(), String>, ()> {
    tokio::time::timeout(Duration::from_secs(15), stopped_gate.wait_entered())
        .await
        .expect("manager teardown must reach the Stopped callback");
    stopped_gate.release();
    wait_until_session_drained(&client.telepathy, &drained_peer).await;
    release();

    tokio::time::timeout(Duration::from_secs(15), async {
        tokio::select! {
            biased;
            result = restart => Ok(result.expect("restart task must not panic")),
            _ = wait_until_session_installed(&client.telepathy, &peer) => Err(()),
        }
    })
    .await
    .unwrap_or_else(|elapsed| {
        panic!(
            "neither restart_manager() nor a session for {peer} materialised within 15s ({elapsed})"
        )
    })
}

/// Polls the live directory (the same idiom as common::wait_for_sessions)
/// until the iteration's drain has removed the pre-existing session for peer.
async fn wait_until_session_drained(telepathy: &RecordingHandle, peer: &PublicKey) {
    let mut poll = tokio::time::interval(Duration::from_millis(20));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        poll.tick().await;
        if telepathy.session(peer).await.is_none() {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "manager teardown did not drain the session for {peer} within 15s"
        );
    }
}

fn assert_stale_task_rejected(
    outcome: Result<Result<(), String>, ()>,
    finding: &str,
    peer: PublicKey,
) {
    match outcome {
        Ok(Ok(())) => {}
        Ok(Err(error)) => panic!("{finding}: restart_manager() failed: {error}"),
        Err(()) => panic!(
            "{finding}: stale task installed a session for {peer} after the manager teardown \
             drained the session map; restart_manager() never completes because the \
             torn-down iteration joins that task, now parked in session_outer"
        ),
    }
}

/// Finding manager_dials-1 (confirmed).
///
/// Mechanism: Sessions::open_session awaits
/// emit_outbound_status(peer, generation, Connecting) BEFORE its select!
/// registers on cancel_outbound_connections. The manager's teardown cancels
/// direct dials with cancel_outbound_connections.notify_waiters(), which
/// stores no permit and only wakes tasks that are already parked on
/// notified(). A dial task that is still inside its Connecting callback
/// therefore misses the cancellation, and once the callback returns it runs
/// connect() and initialize_session() without re-validating the attempt
/// generation or the manager iteration (unlike open_room_session, which
/// re-checks launch.cancel / is_current_room_dial after connect).
///
/// Interleaving forced by this test (every step is gated on an observed
/// condition; no scheduling assumptions):
///  1. A holds a live session with the helper peer C.
///  2. A dials B; the dial task parks inside session_status(Connecting).
///  3. restart_manager() cancels A's iteration; the teardown parks in
///     manager_state(Stopped), right before notify_waiters().
///  4. Stopped is released. The manager runs notify_waiters() (no waiter
///     is registered, so nothing is woken), clears outbound_attempts, and
///     starts reset_sessions(), which drains A's session with C.
///  5. Once that session is gone from A's session map the dial is released.
///     notified() stays pending forever; it connects to B and installs a
///     session on the torn-down iteration.
///
/// What fails on current code: a session for B appears in A's session_states
/// while restart_manager() is still pending, and the restart never completes
/// because the old iteration is joining a dial task that now runs
/// session_outer (assertion: "manager_dials-1: stale task installed a
/// session ... after the manager teardown drained the session map").
///
/// Fix direction: give direct dials a per-iteration cancellation token (room
/// dials already carry launch.cancel) and/or re-check
/// is_current_direct_attempt plus stop_manager / iteration_cancellation
/// after connect() resolves, before initialize_session.
#[tokio::test(flavor = "multi_thread")]
async fn race_manager_dials_parked_connecting_dial_survives_manager_teardown() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let key_c = SecretKey::generate();
    let contact_a = Contact::new(
        "race-manager-dials-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "race-manager-dials-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let contact_c = Contact::new(
        "race-manager-dials-helper-c".to_string(),
        key_c.public().to_string(),
    )
    .expect("contact c invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_c = contact_c.get_peer_id();

    let stopped_gate = Gate::default();
    let client_a = Arc::new(
        build_gated_client(
            relay_map,
            key_a,
            vec![contact_b.clone(), contact_c.clone()],
            &codec_config,
            mock_host(),
            stopped_gate.clone(),
        )
        .await,
    );
    let client_c = build_client_with(
        relay_map,
        key_c,
        vec![contact_a.clone()],
        &codec_config,
        mock_host(),
        Arc::new(Mutex::new(Vec::new())),
        CallbackSpec {
            lifecycle: ManagerLifecycle::Restartable,
            ..Default::default()
        },
    )
    .await;
    let client_b =
        build_peer_client(relay_map, key_b, vec![contact_a.clone()], &codec_config).await;

    // 1. A holds a live session with C.
    client_a.telepathy.start_session(&contact_c).await;
    client_a
        .session_status_probe
        .wait_for(peer_c.as_bytes(), connected_status())
        .await;
    client_c
        .session_status_probe
        .wait_for(peer_a.as_bytes(), connected_status())
        .await;

    // 2. Park A's outbound dial to B inside its Connecting emission, before
    //    the dial task has registered on cancel_outbound_connections.
    client_a.session_status_probe.park_connecting();
    client_a.telepathy.start_session(&contact_b).await;
    client_a
        .session_status_probe
        .wait_for(peer_b.as_bytes(), SessionStatus::Connecting)
        .await;
    assert!(
        client_a.telepathy.session(&peer_b).await.is_none(),
        "precondition: the parked dial has not installed a session yet"
    );

    // 3-5. Restart A, run the teardown past reset_sessions while the dial
    //      stays parked, then release the dial.
    let restart = spawn_restart(&client_a);
    let outcome = restart_with_parked_task_released_after_teardown(
        &client_a,
        peer_b,
        peer_c,
        stopped_gate,
        restart,
        || client_a.session_status_probe.release_connecting(),
    )
    .await;
    assert_stale_task_rejected(outcome, "manager_dials-1", peer_b);

    tokio::time::timeout(Duration::from_secs(15), client_a.telepathy.shutdown())
        .await
        .expect("A shutdown should complete once the dial observed the teardown");
    tokio::time::timeout(Duration::from_secs(15), client_b.shutdown())
        .await
        .expect("B shutdown should complete");
    tokio::time::timeout(Duration::from_secs(15), client_c.telepathy.shutdown())
        .await
        .expect("C shutdown should complete");
}
