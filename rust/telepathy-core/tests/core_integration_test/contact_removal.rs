//! Removing a contact retires only that contact. A per-peer revision and token
//! keep the protections a whole-runtime replacement used to give for free.
//!
//! Coverage rows C9 to C11 of phase 3 of
//! docs/plans/2026-12-18-002-fix-network-race-audit-findings-plan.md. Each must
//! fail against a version of the phase that only stops removal from replacing
//! the runtime. C12 is
//! `race_session_collision_restart_lets_parked_incoming_session_survive`.
use super::common::*;
use iroh::SecretKey;
use std::future::{Future, poll_fn};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::overlay::Overlay;
use telepathy_core::types::{CallState, CodecConfig, Contact, NetworkConfig, ScreenshareConfig};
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

async fn wait_for_session<H>(handle: &MockTelepathyHandle<H>, contact: &Contact, label: &str)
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
async fn assert_no_session_for<H>(handle: &MockTelepathyHandle<H>, contact: &Contact, label: &str)
where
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
    let mock = construct_mock_callbacks(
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
    let network = NetworkConfig::mock(
        0,
        shared_relay_map(),
        None,
        None,
        None,
        Some(shared_address_lookup().clone()),
    );
    let mut alice: MockTelepathyHandle<_> = TelepathyHandle::new(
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
    let lookups = bob
        .contact_lookup_probe
        .count(alice_contact.get_peer_id().as_bytes());
    alice.shutdown().await;
    bob.telepathy.shutdown().await;
    assert_eq!(
        refused.as_deref(),
        Some(RUNTIME_SUPERSEDED),
        "C9: a start recorded before its contact was removed must be refused at submit"
    );
    assert_eq!(lookups, 0, "C9: bob was dialed after alice removed him");
}

/// C10 (guard): Alice removes Bob while her dial to him is in flight (parked in
/// the contact lookup that precedes admission), then adds him back. The new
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

    // The frontend never answers the lookup for this first dial.
    alice
        .contact_lookup_probe
        .park_next(bob_contact.get_peer_id().as_bytes());
    alice.telepathy.start_session(&bob_contact).await;
    alice.contact_lookup_probe.wait_parked().await;

    alice.remove_contact(&bob_contact).await;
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
    alice.contact_lookup_probe.release_parked();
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
