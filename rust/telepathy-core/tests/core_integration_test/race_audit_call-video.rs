//! Network race audit reproductions: call-video scope.
//! See docs/findings/2026-12-18-network-race-audit/call-video.md

use super::common;
use super::common::{
    ClientHarness, DEFAULT_SAMPLE_RATE, PendingAcceptProbe, TwoClientShutdownGuard,
    build_client_with_accept_probe, call_state_snapshot, init_test_tracing, shared_relay_map,
    start_ready_manager, wait_for_connected, wait_for_log_line, wait_for_sessions,
};
use iroh::{RelayMap, SecretKey};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::internal::callbacks::{MockCoreCallbacks, MockCoreStatisticsCallback};
use telepathy_core::overlay::Overlay;
use telepathy_core::types::Contact;
use telepathy_core::types::{CallState, CodecConfig, NetworkConfig, ScreenshareConfig};
use tokio::sync::Notify;

/// Parks the statistics `post` observation once armed. `statistics_collector`
/// awaits `post(...)` inline in its `update_interval` arm, so a parked `post`
/// keeps the collector from observing its cancellation; `CallAudio::stop` then
/// blocks on the statistics join inside `run_direct_call`, before
/// `call_handshake` releases the call slot.
#[derive(Clone, Default)]
struct StatisticsPark {
    armed: Arc<AtomicBool>,
    entered: Arc<AtomicUsize>,
    entered_notify: Arc<Notify>,
    released: Arc<AtomicBool>,
    released_notify: Arc<Notify>,
}

impl StatisticsPark {
    fn arm(&self) {
        self.armed.store(true, Relaxed);
    }

    async fn wait_entered(&self) {
        loop {
            let notified = self.entered_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.entered.load(Relaxed) >= 1 {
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
        self.entered.fetch_add(1, Relaxed);
        self.entered_notify.notify_waiters();
        notified.await;
    }
}

/// Every observation resolves immediately except `statistics_callback().post`
/// once the park is armed. Mirrors `construct_mock_callbacks` in `common.rs`,
/// which has no control point for `post`.
fn statistics_parked_callbacks(
    contacts: Vec<Contact>,
    call_states: Arc<Mutex<Vec<CallState>>>,
    park: StatisticsPark,
) -> MockCoreCallbacks {
    let mut mock = MockCoreCallbacks::new();
    let lookup_contacts = contacts.clone();

    mock.expect_session_status()
        .returning(|_, _| Box::pin(async {}));
    mock.expect_manager_state()
        .times(..)
        .returning(|_| Box::pin(async {}));
    mock.expect_get_contacts().returning(move || {
        let contacts = contacts.clone();
        Box::pin(async move { contacts })
    });
    mock.expect_get_contact()
        .returning(move |peer_id: Vec<u8>| {
            let contacts = lookup_contacts.clone();
            Box::pin(async move {
                contacts
                    .iter()
                    .find(|contact| contact.get_peer_id().as_bytes() == peer_id.as_slice())
                    .cloned()
            })
        });
    mock.expect_video_lifecycle()
        .times(..)
        .returning(|_| Box::pin(async {}));
    mock.expect_get_accept_handle()
        .returning(|_, _, _| tokio::spawn(async { true }));
    mock.expect_message_received()
        .times(..)
        .returning(|_| Box::pin(async {}));
    mock.expect_call_state().returning(move |state| {
        let call_states = call_states.clone();
        Box::pin(async move {
            call_states.lock().unwrap().push(state);
        })
    });
    mock.expect_statistics_callback().returning(move || {
        let park = park.clone();
        let mut mock = MockCoreStatisticsCallback::new();
        mock.expect_post().returning(move |_| {
            let park = park.clone();
            Box::pin(async move {
                if park.armed.load(Relaxed) {
                    park.wait_released().await;
                }
            })
        });
        mock
    });

    mock
}

fn mock_host() -> MockAudioHost<MockAudioInput, MockAudioOutput> {
    MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    )
}

async fn build_client_with_statistics_park(
    relay_map: &RelayMap,
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    call_states: Arc<Mutex<Vec<CallState>>>,
    park: StatisticsPark,
) -> ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>> {
    let network_config = NetworkConfig::mock(
        0,
        relay_map,
        None,
        None,
        None,
        Some(common::shared_address_lookup().clone()),
    );
    let mock = statistics_parked_callbacks(contacts, call_states, park);
    let mut telepathy: common::MockTelepathyHandle<_> = TelepathyHandle::new(
        mock_host(),
        &network_config,
        &ScreenshareConfig::default(),
        &Overlay::default(),
        codec_config,
        mock,
    );
    start_ready_manager(&mut telepathy, &identity).await;

    ClientHarness {
        telepathy,
        is_active: Arc::new(AtomicBool::new(false)),
        contact_lookup_probe: Default::default(),
        session_status_probe: Default::default(),
    }
}

fn is_call_ended(state: &CallState) -> bool {
    matches!(state, CallState::CallEnded(..))
}

/// Releases the park when the test unwinds, so a failing assertion never leaves
/// the session task pinned on the statistics join while the shutdown guard runs.
struct ReleaseOnDrop(StatisticsPark);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        self.0.release();
    }
}

/// Finding `call-video-1`
/// (docs/findings/2026-12-18-network-race-audit/call-video.md#call-video-1).
///
/// Mechanism: `run_direct_call` awaits `audio.stop()` before `call_handshake`
/// releases the call slot, and `CallAudio::stop` joins the statistics collector,
/// whose loop awaits `callback.post(...)` inline. A frontend that stops answering
/// `post` therefore pins the whole call teardown after the controller has exited:
/// the slot stays `ActiveDirect`, no `CallEnded` is delivered, and every later
/// call on the client fails with `CallAlreadyActive`.
///
/// Interleaving forced by the test:
/// 1. Alice and Bob reach `Connected`.
/// 2. Alice's statistics collector is parked inside `post` (observable via
///    `entered`), so it can no longer observe its cancellation.
/// 3. Bob hangs up. Alice's controller reads the `Goodbye` and returns
///    (`call_controller_result`); her teardown then parks on the statistics join.
/// 4. Within a bounded window Alice must observe `CallEnded` and her slot must
///    be idle. On the current code neither happens and a redial fails with
///    `CallAlreadyActive`.
#[tokio::test(flavor = "multi_thread")]
async fn race_audit_call_video_parked_statistics_post_pins_call_teardown() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("audit-video-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("audit-video-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_b = PendingAcceptProbe::default();
    let park_a = StatisticsPark::default();

    let client_a = build_client_with_statistics_park(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        call_states_a.clone(),
        park_a.clone(),
    )
    .await;
    let client_b = build_client_with_accept_probe(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        mock_host(),
        call_states_b.clone(),
        accept_probe_b.clone(),
    )
    .await;
    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };
    // Declared after the shutdown guard so it drops first on unwind.
    let _release_park_on_unwind = ReleaseOnDrop(park_a.clone());

    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice starts the call");
    accept_probe_b.wait_opened().await;
    accept_probe_b.accept();
    wait_for_connected(&call_states_a, "alice connects").await;
    wait_for_connected(&call_states_b, "bob connects").await;

    // Park Alice's statistics collector inside `post` so it cannot observe its
    // cancellation once the call ends.
    park_a.arm();
    tokio::time::timeout(Duration::from_secs(10), park_a.wait_entered())
        .await
        .expect("alice's statistics collector parks inside `post` once armed");

    // Bob hangs up; Alice's controller exits on the Goodbye and her teardown
    // blocks on the statistics join with the slot still held.
    client_b.telepathy.end_call().await;
    wait_for_log_line(
        &["call_controller_result"],
        "alice's call controller exits on bob's goodbye",
    )
    .await;

    // Bounded window for the terminal state the frontend needs.
    let window = Duration::from_secs(3);
    let deadline = tokio::time::Instant::now() + window;
    loop {
        if call_state_snapshot(&call_states_a)
            .iter()
            .any(is_call_ended)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "call-video-1: alice must observe CallEnded after bob hung up even while her +             frontend stops answering statistics posts; observed {:?}, slot {:?}",
            call_state_snapshot(&call_states_a),
            client_a.telepathy.call_slot().snapshot().map(|s| s.state)
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_call_slot_idle_after_teardown(&client_a).await;

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

async fn assert_call_slot_idle_after_teardown(
    client: &ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let state = client
            .telepathy
            .call_slot()
            .snapshot()
            .expect("call slot snapshot")
            .state;
        if state == CallSlotState::Idle {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "call-video-1: the call slot must be released after the remote hang-up even while \
             the frontend stops answering statistics posts; slot {state:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}
