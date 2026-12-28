//! Removing a contact retires only that contact, through a token per peer.
use crate::common::*;
use crate::signals::Gate;
use iroh::SecretKey;
use std::future::{Future, poll_fn};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};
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
    build_client(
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

async fn poll_once_pending<F: Future>(future: std::pin::Pin<&mut F>) -> bool {
    let mut future = future;
    poll_fn(|context| Poll::Ready(future.as_mut().poll(context).is_pending())).await
}

/// A start that recorded the contact before its removal must be refused at submit. The
/// removal leaves the runtime revision alone, so only the peer token can refuse it.
#[tokio::test(flavor = "multi_thread")]
async fn contact_removal_supersedes_a_start_recorded_before_it() {
    init_test_tracing();
    let (alice_key, alice_contact) = identity("Alice Nakamura");
    let (bob_key, bob_contact) = identity("Bob Okafor");
    let bob = peer(bob_key, &alice_contact, States::default()).await;

    // Alice's manager setup parks on Starting, so her runtime is not ready.
    let gate = Gate::default();
    let alice = unstarted_handle(
        &in_process_network_config(0, shared_relay_map()),
        CallbackSpec {
            lifecycle: ManagerLifecycle::StartingGate(gate.clone()),
            ..Default::default()
        },
        SessionStatusProbe::default(),
    );
    alice
        .set_identity(&alice_key.to_bytes(), Vec::new(), Vec::new())
        .await
        .expect("configure alice's identity");
    alice.start_manager().await;
    gate.wait_entered().await;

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

/// The frontend takes a deleted contact off its list itself, so the session that the
/// removal ends reports nothing. An `Inactive` for it would name a contact that is gone.
#[tokio::test(flavor = "multi_thread")]
async fn a_removed_contacts_session_ends_without_a_status() {
    init_test_tracing();
    let (alice_key, alice_contact) = identity("Alice Nakamura");
    let (bob_key, bob_contact) = identity("Bob Okafor");
    let alice = peer(alice_key, &bob_contact, States::default()).await;
    let bob = peer(bob_key, &alice_contact, States::default()).await;
    let bob_id = bob_contact.get_peer_id();
    bob.telepathy.start_session(&alice_contact).await;
    let connected = SessionStatus::Connected {
        relayed: false,
        remote_address: String::new(),
    };
    alice
        .session_status_probe
        .wait_for(bob_id.as_bytes(), connected)
        .await;
    let session = alice.telepathy.session_id(&bob_id).await.unwrap();

    alice.remove_contact(&bob_contact).await;
    wait_for_log_line(
        &["session_cleaned_up", &session.to_string()],
        "the removed contact's session ends",
    )
    .await;
    // The shutdown delivers what the frontend has not heard yet.
    alice.telepathy.shutdown().await;
    let last_status = alice.session_status_probe.status(bob_id.as_bytes());
    bob.telepathy.shutdown().await;

    assert!(
        matches!(last_status, Some(SessionStatus::Connected { .. })),
        "the removed contact's session reported {last_status:?}"
    );
}

/// The removal must end the dial in flight. Otherwise the re-add coalesces into it and
/// never connects.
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

/// Polls for a `CallEnded` at or after index `after`.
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

fn connected_index(call_states: &Arc<Mutex<Vec<CallState>>>, label: &str) -> usize {
    call_state_snapshot(call_states)
        .iter()
        .position(|state| matches!(state, CallState::Connected))
        .unwrap_or_else(|| panic!("{label} transcript must contain the Connected observation"))
}

/// Finding `facade-1` in `docs/findings/2026-12-18-network-race-audit/facade.md`. The app
/// locks deletion of the call target only, so any other contact can be deleted during a
/// call.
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

    // Whether the removal restarts the manager does not matter here.
    let client_a = build_client_with(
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
        CallbackSpec {
            lifecycle: ManagerLifecycle::Restartable,
            ..Default::default()
        },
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

    client_a.remove_contact(&contact_c).await;

    let ended_a = call_ended_after(&call_states_a, after_connected_a).await;
    let ended_b = call_ended_after(&call_states_b, after_connected_b).await;
    let slot = client_a.telepathy.call_slot().snapshot();

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;

    assert!(
        ended_a.is_none() && ended_b.is_none() && slot.state == CallSlotState::ActiveDirect,
        "BUG facade-1: deleting bystander contact C ended the active call with B; expected the call to stay connected: client_a={ended_a:?} client_b={ended_b:?} slot={slot:?}"
    );
}

/// The user can retry a contact as soon as it shows as offline.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_right_after_a_session_ended_dials_again() {
    init_test_tracing();
    let (alice_key, alice_contact) = identity("Alice Nakamura");
    let (bob_key, bob_contact) = identity("Bob Okafor");
    let alice = peer(alice_key, &bob_contact, States::default()).await;
    let bob = peer(bob_key, &alice_contact, States::default()).await;
    let bob_peer = bob_contact.get_peer_id();
    let statuses = &alice.session_status_probe;

    alice.telepathy.start_session(&bob_contact).await;
    for retry in 1..=10 {
        wait_for_session(&alice.telepathy, &bob_contact, "the dial connects").await;
        wait_for_session(&bob.telepathy, &alice_contact, "bob admits alice").await;
        bob.remove_contact(&alice_contact).await;
        bob.telepathy.update_contact(&alice_contact);
        statuses
            .wait_for(bob_peer.as_bytes(), SessionStatus::Inactive)
            .await;
        alice
            .telepathy
            .try_start_session(&bob_contact)
            .await
            .unwrap();
        timeout(
            BOUND,
            statuses.wait_for(bob_peer.as_bytes(), SessionStatus::Connecting),
        )
        .await
        .unwrap_or_else(|_| panic!("nothing dials after retry {retry}"));
    }
    alice.telepathy.shutdown().await;
    bob.telepathy.shutdown().await;
}
