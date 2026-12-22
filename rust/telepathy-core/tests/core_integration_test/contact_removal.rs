//! Removing a contact retires only that contact. A per-peer revision and token
//! keep the protections a whole-runtime replacement used to give for free.
//!
//! Coverage rows C9 to C11 of phase 3 of
//! docs/plans/2026-12-18-002-fix-network-race-audit-findings-plan.md. Each must
//! fail against a version of the phase that only stops removal from replacing
//! the runtime. C12 is
//! `race_session_collision_restart_lets_parked_incoming_session_survive`.
use crate::common::*;
use iroh::SecretKey;
use std::future::{Future, poll_fn};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::overlay::Overlay;
use telepathy_core::types::{CallState, CodecConfig, Contact, ScreenshareConfig, SessionStatus};
use tokio::time::{Instant, sleep, timeout};

/// How long any step may take once its trigger happened.
const BOUND: Duration = Duration::from_secs(10);
/// How long a removed contact is watched for a session it must never get.
const QUIET: Duration = Duration::from_secs(2);
/// User-facing text of `ErrorKind::RuntimeSuperseded`.
const RUNTIME_SUPERSEDED: &str =
    "Runtime configuration was superseded before the session manager applied it";

type Peer = ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>;
type States = Arc<Mutex<Vec<CallState>>>;

fn identity(nickname: &str) -> (SecretKey, Contact) {
    let key = SecretKey::generate();
    let contact = Contact::new(nickname.to_owned(), key.public().to_string()).unwrap();
    (key, contact)
}

fn codec() -> CodecConfig {
    CodecConfig::new(true, true, 5.0)
}

fn mock_host() -> MockAudioHost<MockAudioInput, MockAudioOutput> {
    MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    )
}

/// A client that knows `contact` but dials nobody on its own.
async fn peer(key: SecretKey, contact: &Contact, states: States) -> Peer {
    build_client_with_lookup_contacts(
        shared_relay_map(),
        key,
        vec![contact.clone()],
        &codec(),
        mock_host(),
        states,
    )
    .await
}

async fn wait_for_session<H>(handle: &RecordingTelepathyHandle<H>, contact: &Contact, label: &str)
where
    H: telepathy_audio::devices::AudioHost + Send + Sync + Clone + 'static,
{
    let deadline = Instant::now() + BOUND;
    while handle.session_id(&contact.get_peer_id()).await.is_none() {
        assert!(Instant::now() < deadline, "{label}");
        sleep(Duration::from_millis(20)).await;
    }
}

/// Asserts for [`QUIET`] that `handle` never holds a session with `contact`.
async fn assert_no_session_for<H>(
    handle: &RecordingTelepathyHandle<H>,
    contact: &Contact,
    label: &str,
) where
    H: telepathy_audio::devices::AudioHost + Send + Sync + Clone + 'static,
{
    let deadline = Instant::now() + QUIET;
    while Instant::now() < deadline {
        assert!(
            handle.session_id(&contact.get_peer_id()).await.is_none(),
            "{label}"
        );
        sleep(Duration::from_millis(20)).await;
    }
}

/// Polls `future` once and reports whether it is still pending.
async fn poll_once_pending<F: Future>(future: std::pin::Pin<&mut F>) -> bool {
    let mut future = future;
    poll_fn(|context| Poll::Ready(future.as_mut().poll(context).is_pending())).await
}

/// C9 (guard): a public start records the contact, then a removal of that
/// contact lands while the start waits for the runtime, then the start submits.
/// The start must be refused and nothing may dial the removed contact. Without
/// the peer revision the submit sees an unchanged runtime revision and dials.
#[tokio::test(flavor = "multi_thread")]
async fn contact_removal_supersedes_a_start_recorded_before_it() {
    init_test_tracing();
    let (alice_key, alice_contact) = identity("Alice Nakamura");
    let (bob_key, bob_contact) = identity("Bob Okafor");
    let bob = peer(bob_key, &alice_contact, States::default()).await;

    // Alice's manager setup parks on Starting, so her runtime is not ready.
    let gate = ManagerStartingGate::new();
    let mock = recording_callbacks(
        vec![bob_contact.clone()],
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
        States::default(),
        None,
        ManagerLifecycle::StartingGate(gate.clone()),
        None,
        None,
        None,
        None,
    );
    let network = in_process_network_config(0, shared_relay_map());
    let mut alice: RecordingTelepathyHandle<_> = TelepathyHandle::new(
        mock_host(),
        &network,
        &ScreenshareConfig::default(),
        &Overlay::default(),
        &codec(),
        mock,
    );
    alice
        .set_identity(&alice_key.to_bytes())
        .await
        .expect("configure alice's identity");
    alice.start_manager().await;
    gate.wait_started().await;

    // One poll records Bob and leaves the start waiting for readiness.
    let mut start = Box::pin(alice.try_start_session(&bob_contact));
    assert!(
        poll_once_pending(start.as_mut()).await,
        "precondition: the start waits for the runtime after recording bob"
    );
    alice.stop_session(&bob_contact).await;
    gate.release();

    let result = timeout(BOUND, start)
        .await
        .expect("the start resolves once the runtime applies");
    let refused = result.as_ref().err().map(ToString::to_string);
    assert_no_session_for(&alice, &bob_contact, "C9: alice dialed a removed contact").await;
    let dialed = bob
        .telepathy
        .session_id(&alice_contact.get_peer_id())
        .await
        .is_some();
    alice.shutdown().await;
    bob.telepathy.shutdown().await;
    assert_eq!(
        refused.as_deref(),
        Some(RUNTIME_SUPERSEDED),
        "C9: a start recorded before its contact was removed must be refused at submit"
    );
    assert!(!dialed, "C9: bob was dialed after alice removed him");
}

/// C10 (guard): Alice removes Bob while her dial to him is in flight (waiting for
/// the frontend to answer its Connecting status), then adds him back. The new
/// start must connect. Without the peer token the old dial stays parked, the
/// re-add coalesces into it and never connects.
#[tokio::test(flavor = "multi_thread")]
async fn contact_removal_with_a_dial_in_flight_then_re_add_connects() {
    init_test_tracing();
    let (alice_key, alice_contact) = identity("Alice Nakamura");
    let (bob_key, bob_contact) = identity("Bob Okafor");
    let alice_states = States::default();
    let bob_states = States::default();
    let alice = peer(alice_key, &bob_contact, alice_states.clone()).await;
    let bob = peer(bob_key, &alice_contact, bob_states.clone()).await;

    // The frontend answers the first dial's Connecting only after the removal.
    let bob_peer = bob_contact.get_peer_id();
    alice.session_status_probe.park_connecting();
    alice.telepathy.start_session(&bob_contact).await;
    alice
        .session_status_probe
        .wait_for(bob_peer.as_bytes(), SessionStatus::Connecting)
        .await;

    alice.remove_contact(&bob_contact).await;
    wait_for_log_line(
        &["outbound_connection_peer_retired", &bob_peer.to_string()],
        "the removal ends the dial although the frontend has not answered",
    )
    .await;
    alice.session_status_probe.release_connecting();
    alice.telepathy.start_session(&bob_contact).await;

    wait_for_session(
        &alice.telepathy,
        &bob_contact,
        "C10: re-adding a contact whose dial was in flight at removal must connect",
    )
    .await;
    wait_for_session(&bob.telepathy, &alice_contact, "bob never admitted alice").await;
    alice
        .telepathy
        .start_call(&bob_contact)
        .await
        .expect("C10: a call to the re-added contact starts");
    timeout(BOUND, async {
        wait_for_connected(&alice_states, "alice").await;
        wait_for_connected(&bob_states, "bob").await;
    })
    .await
    .expect("C10: the call to the re-added contact connects");
    alice.telepathy.end_call().await;
    alice.telepathy.shutdown().await;
    bob.telepathy.shutdown().await;
}

/// C11 (guard): Bob dials Alice and her accept waits for the frontend to look
/// him up. Alice removes Bob, then the lookup answers. The accept must not
/// publish a session for the removed contact. Without the peer token the
/// accept resumes in the unchanged iteration and publishes it.
#[tokio::test(flavor = "multi_thread")]
async fn contact_removal_refuses_the_removed_contacts_parked_accept() {
    init_test_tracing();
    let (alice_key, alice_contact) = identity("Alice Nakamura");
    let (bob_key, bob_contact) = identity("Bob Okafor");
    let alice = peer(alice_key, &bob_contact, States::default()).await;
    let bob = peer(bob_key, &alice_contact, States::default()).await;

    alice
        .contact_lookup_probe
        .park_next(bob_contact.get_peer_id().as_bytes());
    bob.telepathy.start_session(&alice_contact).await;
    alice.contact_lookup_probe.wait_parked().await;

    alice.remove_contact(&bob_contact).await;
    alice.contact_lookup_probe.release_parked();

    assert_no_session_for(
        &alice.telepathy,
        &bob_contact,
        "C11: the removed contact's parked accept published a session",
    )
    .await;
    alice.telepathy.shutdown().await;
    bob.telepathy.shutdown().await;
}

/// Polls the call-state transcript for a `CallEnded` at or after `after`.
/// Bounded, so a terminal event that the backend emits is found
/// deterministically and a missing one costs only the poll window.
async fn call_ended_after(
    call_states: &Arc<Mutex<Vec<CallState>>>,
    after: usize,
) -> Option<(usize, String, bool)> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let states = call_state_snapshot(call_states);
        let found = states
            .iter()
            .skip(after)
            .position(|state| matches!(state, CallState::CallEnded(..)));
        if let Some(offset) = found {
            let CallState::CallEnded(reason, by_remote) = &states[after + offset] else {
                unreachable!("position matched CallEnded");
            };
            return Some((after + offset, reason.clone(), *by_remote));
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        sleep(Duration::from_millis(25)).await;
    }
}

/// Index of the first `Connected` observation in the transcript.
fn connected_index(call_states: &Arc<Mutex<Vec<CallState>>>, label: &str) -> usize {
    call_state_snapshot(call_states)
        .iter()
        .position(|state| matches!(state, CallState::Connected))
        .unwrap_or_else(|| panic!("{label} transcript must contain the Connected observation"))
}

/// Finding `facade-1`: removing a contact replaces the whole desired runtime
/// (`RuntimeIntent::remove_desired_contact_infallible` advances the revision),
/// which cancels the manager iteration and tears down every session, including
/// the one carrying a call with a different peer.
///
/// The contact editor only locks deletion of the call target
/// (`ContactWidgetState::_isCallTarget`), so deleting any other contact while a
/// call is connected is a supported user action.
///
/// Interleaving forced by the test:
/// 1. A saves the bystander C (offline) and is in a connected call with B.
/// 2. A deletes C through the same entry point the editor uses:
///    `stop_session(C)`, then waits for the replacement runtime to be applied.
/// 3. The test requires no `CallEnded` on either side and the slot still
///    `ActiveDirect`.
#[tokio::test(flavor = "multi_thread")]
async fn race_audit_facade_removing_bystander_contact_ends_active_call() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let contact_c = Contact::new(
        "client-c".to_string(),
        SecretKey::generate().public().to_string(),
    )
    .expect("contact c invalid");

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));

    // Any number of manager cycles is accepted: today the removal replaces the
    // runtime (two cycles); a fix that keeps the call must not depend on whether
    // the manager restarts.
    let client_a = build_client_with_options(
        relay_map,
        key_a,
        vec![contact_b.clone(), contact_c.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
        None,
        ManagerLifecycle::Restartable,
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_b.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_a.telepathy.start_session(&contact_c).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("client a should start the outgoing call");
    wait_for_connected(&call_states_a, "client a").await;
    wait_for_connected(&call_states_b, "client b").await;
    let after_connected_a = connected_index(&call_states_a, "client a") + 1;
    let after_connected_b = connected_index(&call_states_b, "client b") + 1;

    // Delete the bystander through the "contact deleted" entry point and wait
    // for the replacement runtime to be applied: by then the superseded
    // iteration has joined its workers, so a torn-down call is already terminal.
    client_a.remove_contact(&contact_c).await;

    let ended_a = call_ended_after(&call_states_a, after_connected_a).await;
    let ended_b = call_ended_after(&call_states_b, after_connected_b).await;
    let slot = client_a
        .telepathy
        .call_slot()
        .snapshot()
        .expect("call slot snapshot should succeed");

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;

    assert!(
        ended_a.is_none() && ended_b.is_none() && slot.state == CallSlotState::ActiveDirect,
        "BUG facade-1: deleting bystander contact C ended the active call with B; expected the call to stay connected: client_a={ended_a:?} client_b={ended_b:?} slot={slot:?}"
    );
}
