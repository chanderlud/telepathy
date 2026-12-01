//! Race-hunt reproductions: manager_dials scope.
//! See docs/findings/2026-12-01-core-race-hunt/manager_dials.md

use super::common::{
    DEFAULT_SAMPLE_RATE, ManagerLifecycle, build_client_with_options, init_test_tracing,
    shared_address_lookup, shared_relay_map,
};
use iroh::{PublicKey, RelayMap, SecretKey};
use std::collections::HashMap;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::internal::callbacks::{MockCoreCallbacks, MockCoreStatisticsCallback};
use telepathy_core::overlay::Overlay;
use telepathy_core::types::Contact;
use telepathy_core::types::{
    CallState, CodecConfig, ManagerState, NetworkConfig, ScreenshareConfig, SessionStatus,
};
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use tokio::time::sleep;
use tracing::info;

type Host = MockAudioHost<MockAudioInput, MockAudioOutput>;
type MockHandle = TelepathyHandle<MockCoreCallbacks, Host>;

/// Cloneable record of `session_status` callbacks that can park the dial task
/// inside its `Connecting` emission. Copied from `common.rs`'s
/// `SessionStatusProbe` because the park primitives there are private and the
/// shared callback constructor has no hook for `ManagerState::Stopped`.
#[derive(Clone)]
struct ParkedStatusProbe {
    statuses: Arc<Mutex<HashMap<Vec<u8>, SessionStatus>>>,
    changed: Arc<Notify>,
    park_connecting: Arc<AtomicBool>,
    connecting_released: watch::Sender<bool>,
}

impl Default for ParkedStatusProbe {
    fn default() -> Self {
        let (connecting_released, _) = watch::channel(true);
        Self {
            statuses: Arc::default(),
            changed: Arc::new(Notify::new()),
            park_connecting: Arc::new(AtomicBool::new(false)),
            connecting_released,
        }
    }
}

impl ParkedStatusProbe {
    /// Records `status` for `peer` and reports whether the caller must park
    /// before returning from the callback.
    fn record(&self, peer: &[u8], status: SessionStatus) -> bool {
        self.statuses
            .lock()
            .unwrap()
            .insert(peer.to_vec(), status.clone());
        self.changed.notify_waiters();
        matches!(status, SessionStatus::Connecting) && self.park_connecting.load(Relaxed)
    }

    fn park_connecting(&self) {
        self.park_connecting.store(true, Relaxed);
        self.connecting_released.send_replace(true);
    }

    fn release_connecting(&self) {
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

    async fn wait_for(&self, peer: &[u8], expected: SessionStatus) {
        let wait = async {
            loop {
                let changed = self.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if let Some(status) = self.statuses.lock().unwrap().get(peer)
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
            let observed = self.statuses.lock().unwrap().get(peer).cloned();
            panic!(
                "timed out waiting for {expected:?} session status for {peer:?}, got {observed:?}"
            );
        }
    }
}

/// One-shot park for the next `get_contact(peer)` call. Copied from
/// `common.rs`'s `ContactLookupProbe` because its `wait_if_parked` is private.
#[derive(Clone, Default)]
struct ContactLookupPark {
    park: Arc<Mutex<Option<Vec<u8>>>>,
    parked: Arc<AtomicBool>,
    parked_notify: Arc<Notify>,
    released: Arc<AtomicBool>,
    released_notify: Arc<Notify>,
}

impl ContactLookupPark {
    fn park_next(&self, peer: &[u8]) {
        *self.park.lock().unwrap() = Some(peer.to_vec());
    }

    /// Positive signal: a `get_contact` call for the armed peer has parked.
    async fn wait_parked(&self) {
        let wait = async {
            loop {
                let parked = self.parked_notify.notified();
                tokio::pin!(parked);
                parked.as_mut().enable();
                if self.parked.load(Relaxed) {
                    return;
                }
                parked.await;
            }
        };
        tokio::time::timeout(Duration::from_secs(60), wait)
            .await
            .expect("timed out waiting for a parked contact lookup");
    }

    fn release_parked(&self) {
        self.released.store(true, Relaxed);
        self.released_notify.notify_waiters();
    }

    async fn wait_if_parked(&self, peer: &[u8]) {
        let armed = {
            let mut park = self.park.lock().unwrap();
            if park.as_deref() == Some(peer) {
                park.take();
                true
            } else {
                false
            }
        };
        if !armed {
            return;
        }
        self.parked.store(true, Relaxed);
        self.parked_notify.notify_waiters();
        loop {
            let released = self.released_notify.notified();
            tokio::pin!(released);
            released.as_mut().enable();
            if self.released.load(Relaxed) {
                return;
            }
            released.await;
        }
    }
}

/// Parks the `manager_state(Stopped)` callback, which `session_manager` emits
/// immediately before `cancel_outbound_connections.notify_waiters()`.
#[derive(Clone, Default)]
struct ManagerStoppedGate {
    entries: Arc<AtomicUsize>,
    entered_notify: Arc<Notify>,
    released: Arc<AtomicBool>,
    released_notify: Arc<Notify>,
}

impl ManagerStoppedGate {
    /// Waits until the manager teardown has reached the `Stopped` callback.
    async fn wait_entered(&self) {
        loop {
            let notified = self.entered_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.entries.load(Relaxed) >= 1 {
                return;
            }
            notified.await;
        }
    }

    fn release(&self) {
        self.released.store(true, Relaxed);
        self.released_notify.notify_waiters();
    }

    async fn wait_released(&self) {
        let notified = self.released_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.released.load(Relaxed) {
            return;
        }
        self.entries.fetch_add(1, Relaxed);
        self.entered_notify.notify_waiters();
        notified.await;
    }
}

struct GatedClient {
    telepathy: MockHandle,
    status_probe: ParkedStatusProbe,
    lookup_park: ContactLookupPark,
}

fn construct_mock_callbacks_with_stopped_gate(
    contacts: Vec<Contact>,
    call_states: Arc<Mutex<Vec<CallState>>>,
    status_probe: ParkedStatusProbe,
    lookup_park: ContactLookupPark,
    stopped_gate: ManagerStoppedGate,
) -> MockCoreCallbacks {
    let mut mock = MockCoreCallbacks::new();

    mock.expect_session_status().returning(move |status, peer| {
        info!("session status got called {status:?} {peer}");
        let park_connecting = status_probe.record(peer.as_bytes(), status.clone());
        let status_probe = status_probe.clone();
        Box::pin(async move {
            if park_connecting {
                status_probe.wait_for_connecting_release().await;
            }
        })
    });

    let gate = stopped_gate;
    mock.expect_manager_state()
        .withf(|state| matches!(state, ManagerState::Stopped))
        .times(..)
        .returning(move |_| {
            let gate = gate.clone();
            Box::pin(async move { gate.wait_released().await })
        });

    mock.expect_manager_state()
        .withf(|state| {
            matches!(
                state,
                ManagerState::Starting | ManagerState::Active | ManagerState::Failed
            )
        })
        .times(..)
        .returning(|_| Box::pin(async move {}));

    let contacts_for_list = contacts.clone();
    mock.expect_get_contacts().returning(move || {
        let contacts = contacts_for_list.clone();
        Box::pin(async move { contacts })
    });

    mock.expect_get_contact().returning(move |peer_id| {
        let contacts = contacts.clone();
        let lookup_park = lookup_park.clone();
        Box::pin(async move {
            lookup_park.wait_if_parked(&peer_id).await;
            contacts
                .iter()
                .find(|contact| contact.get_peer_id().as_bytes() == peer_id.as_slice())
                .cloned()
        })
    });

    mock.expect_video_lifecycle()
        .times(..)
        .returning(move |_| Box::pin(async move {}));

    mock.expect_get_accept_handle().returning(move |_, _, _| {
        info!("accept call called");
        tokio::spawn(async move { true })
    });

    mock.expect_call_state().returning(move |state| {
        info!("got call state: {state:?}");
        let call_states = call_states.clone();
        Box::pin(async move {
            call_states.lock().unwrap().push(state);
        })
    });

    mock.expect_statistics_callback().returning(|| {
        let mut mock = MockCoreStatisticsCallback::new();
        mock.expect_post()
            .returning(move |_| Box::pin(async move {}));
        mock
    });

    mock
}

async fn build_gated_client(
    relay_map: &RelayMap,
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    host: Host,
    stopped_gate: ManagerStoppedGate,
) -> GatedClient {
    let network_config = NetworkConfig::mock(
        0,
        relay_map,
        None,
        None,
        None,
        Some(shared_address_lookup().clone()),
    );
    let screenshare = ScreenshareConfig::default();
    let overlay = Overlay::default();
    let status_probe = ParkedStatusProbe::default();
    let lookup_park = ContactLookupPark::default();
    let mock = construct_mock_callbacks_with_stopped_gate(
        contacts,
        Arc::new(Mutex::new(Vec::new())),
        status_probe.clone(),
        lookup_park.clone(),
        stopped_gate,
    );

    let mut telepathy: MockHandle = TelepathyHandle::new(
        host,
        &network_config,
        &screenshare,
        &overlay,
        codec_config,
        mock,
    );
    *telepathy.inner.core_state.identity.write().await = Some(identity);
    telepathy.start_manager().await;
    telepathy.inner.core_state.manager_active.notified().await;

    GatedClient {
        telepathy,
        status_probe,
        lookup_park,
    }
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
) -> MockHandle {
    build_client_with_options(
        relay_map,
        identity,
        contacts,
        codec_config,
        mock_host(),
        Arc::new(Mutex::new(Vec::new())),
        None,
        ManagerLifecycle::Restartable,
    )
    .await
    .telepathy
}

/// Polls the authoritative session map until `peer` has a session.
async fn wait_until_session_installed(telepathy: &MockHandle, peer: &PublicKey) {
    loop {
        if telepathy
            .inner
            .session_states
            .read()
            .await
            .contains_key(peer)
        {
            return;
        }
        sleep(Duration::from_millis(20)).await;
    }
}

fn spawn_restart(client: &Arc<GatedClient>) -> JoinHandle<Result<(), String>> {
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
/// manager_state(Stopped) delivery - the statement directly before
/// cancel_outbound_connections.notify_waiters() - and released. The notify
/// itself has no observable effect, but reset_sessions() runs right after it
/// and drains session_states under the write lock, so the disappearance of the
/// pre-existing session for drained_peer is a positive, bounded signal that
/// the notify has already happened. Only then does release let the parked
/// task continue, so the task can no longer register on the notify in time.
///
/// Returns Ok(()) when restart completed before any session for peer
/// appeared (the task observed the teardown), Err(()) when a session was
/// installed while the restart was still pending.
async fn restart_with_parked_task_released_after_teardown(
    client: &Arc<GatedClient>,
    peer: PublicKey,
    drained_peer: PublicKey,
    stopped_gate: ManagerStoppedGate,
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

/// Polls the authoritative session map (the same idiom as
/// common::wait_for_sessions) until the pre-existing session for peer has
/// been drained by reset_sessions().
async fn wait_until_session_drained(telepathy: &MockHandle, peer: &PublicKey) {
    let mut poll = tokio::time::interval(Duration::from_millis(20));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        poll.tick().await;
        if telepathy
            .inner
            .session_states
            .read()
            .await
            .get(peer)
            .is_none()
        {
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
/// Mechanism: TelepathyCore::open_session awaits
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

    let stopped_gate = ManagerStoppedGate::default();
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
    let client_c = build_client_with_options(
        relay_map,
        key_c,
        vec![contact_a.clone()],
        &codec_config,
        mock_host(),
        Arc::new(Mutex::new(Vec::new())),
        None,
        ManagerLifecycle::Restartable,
    )
    .await;
    let client_b =
        build_peer_client(relay_map, key_b, vec![contact_a.clone()], &codec_config).await;

    // 1. A holds a live session with C.
    client_a.telepathy.start_session(&contact_c).await;
    client_a
        .status_probe
        .wait_for(peer_c.as_bytes(), connected_status())
        .await;
    client_c
        .session_status_probe
        .wait_for(peer_a.as_bytes(), connected_status())
        .await;

    // 2. Park A's outbound dial to B inside its Connecting emission, before
    //    the dial task has registered on cancel_outbound_connections.
    client_a.status_probe.park_connecting();
    client_a.telepathy.start_session(&contact_b).await;
    client_a
        .status_probe
        .wait_for(peer_b.as_bytes(), SessionStatus::Connecting)
        .await;
    assert!(
        client_a
            .telepathy
            .inner
            .session_states
            .read()
            .await
            .get(&peer_b)
            .is_none(),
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
        || client_a.status_probe.release_connecting(),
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

/// Finding manager_dials-2 (confirmed): incoming-handshake variant of
/// manager_dials-1.
///
/// Mechanism: TelepathyCore::accept_incoming_session selects on
/// stop_manager / iteration_cancellation only while the QUIC handshake is
/// in flight. Once accepting resolves it awaits self.callbacks.get_contact
/// (a platform-channel call in production, so arbitrarily slow) and then calls
/// initialize_session with no further check of either cancellation token or
/// of the manager iteration. Teardown's reset_sessions() drains the map
/// before joining the accept task, so a task parked in get_contact at that
/// moment installs its session AFTER the drain.
///
/// Interleaving forced by this test (every step is gated on an observed
/// condition; no scheduling assumptions):
///  1. B holds a live session with the helper peer C.
///  2. A dials B; B's accept task completes the handshake and parks inside
///     get_contact(A) (one-shot ContactLookupPark).
///  3. restart_manager() on B; the teardown parks in manager_state(Stopped).
///  4. Stopped is released; the manager runs notify_waiters() and starts
///     reset_sessions(), which drains B's session with C.
///  5. Once that session is gone from B's session map the accept task is
///     released; initialize_session installs a session for A on the
///     torn-down iteration and the task runs session_outer.
///
/// What fails on current code: a session for A appears in B's session_states
/// while restart_manager() is still pending, and the restart never completes
/// (assertion: "manager_dials-2: stale task installed a session ...").
///
/// Fix direction: re-check stop_manager.is_cancelled() and
/// iteration_cancellation.is_cancelled() after get_contact resolves and
/// close the connection if either is set, or select the lookup against the
/// tokens as the handshake already does.
#[tokio::test(flavor = "multi_thread")]
async fn race_manager_dials_parked_incoming_accept_survives_manager_teardown() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let key_c = SecretKey::generate();
    let contact_a = Contact::new(
        "race-manager-dials-incoming-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "race-manager-dials-incoming-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let contact_c = Contact::new(
        "race-manager-dials-incoming-helper-c".to_string(),
        key_c.public().to_string(),
    )
    .expect("contact c invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_c = contact_c.get_peer_id();

    let stopped_gate = ManagerStoppedGate::default();
    let client_b = Arc::new(
        build_gated_client(
            relay_map,
            key_b,
            vec![contact_a.clone(), contact_c.clone()],
            &codec_config,
            mock_host(),
            stopped_gate.clone(),
        )
        .await,
    );
    let client_c = build_client_with_options(
        relay_map,
        key_c,
        vec![contact_b.clone()],
        &codec_config,
        mock_host(),
        Arc::new(Mutex::new(Vec::new())),
        None,
        ManagerLifecycle::Restartable,
    )
    .await;
    let client_a =
        build_peer_client(relay_map, key_a, vec![contact_b.clone()], &codec_config).await;

    // 1. B holds a live session with C.
    client_b.telepathy.start_session(&contact_c).await;
    client_b
        .status_probe
        .wait_for(peer_c.as_bytes(), connected_status())
        .await;
    client_c
        .session_status_probe
        .wait_for(peer_b.as_bytes(), connected_status())
        .await;

    // 2. Hold B's next lookup of A, then have A dial B. B's accept task
    //    completes the handshake and parks before initialize_session.
    client_b.lookup_park.park_next(peer_a.as_bytes());
    client_a.start_session(&contact_b).await;
    client_b.lookup_park.wait_parked().await;
    assert!(
        client_b
            .telepathy
            .inner
            .session_states
            .read()
            .await
            .get(&peer_a)
            .is_none(),
        "precondition: the parked accept has not installed a session yet"
    );

    // 3-5. Restart B, run the teardown past reset_sessions while the accept
    //      stays parked, then release it.
    let restart = spawn_restart(&client_b);
    let outcome = restart_with_parked_task_released_after_teardown(
        &client_b,
        peer_a,
        peer_c,
        stopped_gate,
        restart,
        || client_b.lookup_park.release_parked(),
    )
    .await;
    assert_stale_task_rejected(outcome, "manager_dials-2", peer_a);

    tokio::time::timeout(Duration::from_secs(15), client_b.telepathy.shutdown())
        .await
        .expect("B shutdown should complete once the accept observed the teardown");
    tokio::time::timeout(Duration::from_secs(15), client_a.shutdown())
        .await
        .expect("A shutdown should complete");
    tokio::time::timeout(Duration::from_secs(15), client_c.telepathy.shutdown())
        .await
        .expect("C shutdown should complete");
}
