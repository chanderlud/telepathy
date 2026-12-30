//! A device that takes long to open, or never opens (MS-AUDIO-20). The call, room or
//! audio test that waits for it still ends at once when its user or its session ends it.

use crate::common::{
    CallbackCapturingAudioHost, CallbackSpec, ClientHarness, ManagerLifecycle, OutputOpenGate,
    PendingAcceptProbe, StreamErrorProbe, build_client, build_client_with, call_state_snapshot,
    init_test_tracing, shared_relay_map, wait_for_connected, wait_for_sessions,
};
use iroh::SecretKey;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact};
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;

/// Well under the five seconds after which `end_call` stops waiting for a call.
const AT_ONCE: Duration = Duration::from_secs(3);

type Host = CallbackCapturingAudioHost;
type Heard = Arc<Mutex<Vec<CallState>>>;

/// Alice and Bob with a session between them.
struct Pair {
    alice: ClientHarness<Host>,
    bob: ClientHarness<Host>,
    to_alice: Contact,
    to_bob: Contact,
    alice_heard: Heard,
    bob_heard: Heard,
    bob_is_asked: PendingAcceptProbe,
}

impl Pair {
    async fn connected(alice: Host, bob: Host) -> Self {
        init_test_tracing();
        let (alice_key, bob_key) = (SecretKey::generate(), SecretKey::generate());
        let to_alice = contact("Nomvula Dlamini", &alice_key);
        let to_bob = contact("Øyvind Sæther", &bob_key);
        let (alice_heard, bob_heard) = (Heard::default(), Heard::default());
        let bob_is_asked = PendingAcceptProbe::default();
        let codec = CodecConfig::new(true, true, 5.0);
        let alice = build_client(
            shared_relay_map(),
            alice_key,
            vec![to_bob.clone()],
            &codec,
            alice,
            alice_heard.clone(),
        )
        .await;
        // Bob may change his identity, which starts his manager again.
        let bob_frontend = CallbackSpec {
            accept_probe: Some(bob_is_asked.clone()),
            lifecycle: ManagerLifecycle::Restartable,
            ..Default::default()
        };
        let bob = build_client_with(
            shared_relay_map(),
            bob_key,
            vec![to_alice.clone()],
            &codec,
            bob,
            bob_heard.clone(),
            bob_frontend,
        )
        .await;
        alice.telepathy.start_session(&to_bob).await;
        wait_for_sessions(&alice, &to_bob, &bob, &to_alice).await;
        Self {
            alice,
            bob,
            to_alice,
            to_bob,
            alice_heard,
            bob_heard,
            bob_is_asked,
        }
    }

    /// Alice calls for the `nth` time, and Bob accepts.
    async fn call(&self, nth: usize) {
        self.alice.telepathy.start_call(&self.to_bob).await.unwrap();
        self.bob_is_asked.wait_opened_count(nth).await;
        self.bob_is_asked.accept();
    }

    async fn shut_down(self) {
        self.alice.telepathy.shutdown().await;
        self.bob.telepathy.shutdown().await;
    }
}

fn host() -> Host {
    CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
}

fn contact(name: &str, key: &SecretKey) -> Contact {
    Contact::new(name.to_string(), key.public().to_string()).expect("a contact")
}

/// Waits until the driver has the call that `gate` holds up.
async fn is_opening(gate: &OutputOpenGate) {
    let gate = gate.clone();
    tokio::task::spawn_blocking(move || gate.wait_until_entered())
        .await
        .unwrap();
}

fn connections(heard: &Heard) -> usize {
    let heard = call_state_snapshot(heard);
    let connected = |state: &&CallState| matches!(state, CallState::Connected);
    heard.iter().filter(connected).count()
}

/// The message and the side of every end the frontend heard.
fn ends(heard: &Heard) -> Vec<(String, bool)> {
    call_state_snapshot(heard)
        .into_iter()
        .filter_map(|state| match state {
            CallState::CallEnded(message, remote) => Some((message, remote)),
            _ => None,
        })
        .collect()
}

/// Whether `done` came true at once.
async fn at_once(done: impl Fn() -> bool) -> bool {
    let waiting = async {
        while !done() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(AT_ONCE, waiting).await.is_ok()
}

async fn all_closed(streams: &AtomicUsize) -> bool {
    at_once(|| streams.load(Relaxed) == 0).await
}

/// Bob has accepted and waits in the call. Alice's next call waits behind the microphone
/// of the first, and starts once the driver has let go of it.
#[tokio::test(flavor = "multi_thread")]
async fn a_caller_who_hangs_up_while_the_microphone_opens_is_out_of_the_call_at_once() {
    let microphone = OutputOpenGate::default();
    let alice = host().with_input_open_gate(microphone.clone());
    let microphones = Arc::clone(&alice.open_inputs);
    let pair = Pair::connected(alice, host()).await;
    pair.call(1).await;
    is_opening(&microphone).await;
    wait_for_connected(&pair.bob_heard, "bob").await;

    let hung_up = timeout(AT_ONCE, pair.alice.telepathy.end_call()).await;
    let bob_left = at_once(|| !ends(&pair.bob_heard).is_empty()).await;
    let slot = pair.alice.telepathy.call_slot().current();
    let alice_heard = call_state_snapshot(&pair.alice_heard);
    microphone.release();

    assert!(hung_up.is_ok(), "the hang-up waited for the microphone");
    assert!(bob_left, "bob is in a call with nobody");
    assert_eq!(ends(&pair.bob_heard), [(String::new(), true)]);
    assert_eq!(slot, CallSlotState::Idle);
    assert!(
        alice_heard.is_empty(),
        "alice hung up first: {alice_heard:?}"
    );
    pair.call(2).await;
    wait_for_connected(&pair.alice_heard, "alice").await;
    assert_eq!(connections(&pair.bob_heard), 2);
    assert_eq!(microphones.load(Relaxed), 1, "the first microphone is open");
    pair.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_callee_who_hangs_up_while_the_speaker_opens_is_out_of_the_call_at_once() {
    let speaker = OutputOpenGate::default();
    let bob = host().with_output_open_gate(speaker.clone());
    let microphones = Arc::clone(&bob.open_inputs);
    let pair = Pair::connected(host(), bob).await;
    pair.call(1).await;
    is_opening(&speaker).await;
    wait_for_connected(&pair.alice_heard, "alice").await;

    let hung_up = timeout(AT_ONCE, pair.bob.telepathy.end_call()).await;
    let alice_left = at_once(|| !ends(&pair.alice_heard).is_empty()).await;
    let slot = pair.bob.telepathy.call_slot().current();
    speaker.release();

    assert!(hung_up.is_ok(), "the hang-up waited for the speaker");
    assert!(alice_left, "alice is in a call with nobody");
    assert_eq!(ends(&pair.alice_heard), [(String::new(), true)]);
    assert_eq!(slot, CallSlotState::Idle);
    let bob_heard = call_state_snapshot(&pair.bob_heard);
    assert!(bob_heard.is_empty(), "bob hung up first: {bob_heard:?}");
    assert!(all_closed(&microphones).await, "bob's microphone is open");
    pair.shut_down().await;
}

/// Bob's session with Alice ends while the speaker of their call opens. Whatever ended it
/// returns at once, and neither of them stays in the call.
async fn the_session_ends_while_the_speaker_opens(end: impl AsyncFnOnce(&Pair)) {
    let speaker = OutputOpenGate::default();
    let bob = host().with_output_open_gate(speaker.clone());
    let microphones = Arc::clone(&bob.open_inputs);
    let pair = Pair::connected(host(), bob).await;
    pair.call(1).await;
    is_opening(&speaker).await;
    wait_for_connected(&pair.alice_heard, "alice").await;

    let ended = timeout(AT_ONCE, end(&pair)).await;
    let alice_left = at_once(|| !ends(&pair.alice_heard).is_empty()).await;
    let bob_is_free = at_once(|| pair.bob.telepathy.call_slot().current() == CallSlotState::Idle);
    let bob_is_free = bob_is_free.await;
    speaker.release();

    assert!(
        ended.is_ok(),
        "the end of the session waited for the speaker"
    );
    assert!(alice_left, "alice is in a call with nobody");
    assert!(bob_is_free, "bob's call still holds the slot");
    assert_eq!(connections(&pair.bob_heard), 0);
    assert!(all_closed(&microphones).await, "bob's microphone is open");
    pair.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_block_while_the_speaker_opens_ends_the_call_at_once() {
    the_session_ends_while_the_speaker_opens(async |pair| {
        let alice = pair.to_alice.get_peer_id();
        pair.bob.telepathy.block_peer(alice).await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_contact_while_the_speaker_opens_ends_the_call_at_once() {
    the_session_ends_while_the_speaker_opens(async |pair| {
        pair.bob.remove_contact(&pair.to_alice).await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shutdown_while_the_speaker_opens_ends_the_call_at_once() {
    the_session_ends_while_the_speaker_opens(async |pair| pair.bob.telepathy.shutdown().await)
        .await;
}

/// The new identity starts the manager again.
#[tokio::test(flavor = "multi_thread")]
async fn another_identity_while_the_speaker_opens_ends_the_call_at_once() {
    the_session_ends_while_the_speaker_opens(async |pair| {
        let identity = SecretKey::generate().to_bytes();
        let switched = pair.bob.telepathy.set_identity(&identity, vec![], vec![]);
        switched.await.unwrap();
    })
    .await;
}

/// The user can end an audio test while its microphone opens, and start the next one.
#[tokio::test(flavor = "multi_thread")]
async fn an_audio_test_that_is_ended_while_the_microphone_opens_ends_at_once() {
    init_test_tracing();
    let microphone = OutputOpenGate::default();
    let devices = host().with_input_open_gate(microphone.clone());
    let microphones = Arc::clone(&devices.open_inputs);
    let client = build_client(
        shared_relay_map(),
        SecretKey::generate(),
        vec![],
        &CodecConfig::new(true, true, 5.0),
        devices,
        Heard::default(),
    )
    .await;
    let client = Arc::new(client);
    let test = |client: &Arc<ClientHarness<Host>>| {
        let client = Arc::clone(client);
        tokio::spawn(async move { client.telepathy.audio_test().await })
    };
    let first = test(&client);
    is_opening(&microphone).await;

    let ended = timeout(AT_ONCE, client.telepathy.end_call()).await;
    let result = timeout(AT_ONCE, first).await;
    let slot = client.telepathy.call_slot().current();
    let second = test(&client);
    sleep(Duration::from_millis(200)).await;
    let waits_behind = microphones.load(Relaxed) == 0;
    microphone.release();

    assert!(ended.is_ok(), "the end waited for the microphone");
    let result = result.expect("the test waited for the microphone");
    assert!(result.unwrap().is_ok(), "the user ended the test");
    assert_eq!(slot, CallSlotState::Idle);
    assert!(
        waits_behind,
        "the second test overtook the first microphone"
    );
    assert!(at_once(|| microphones.load(Relaxed) == 1).await);
    client.telepathy.end_call().await;
    assert!(second.await.unwrap().is_ok());
    assert_eq!(microphones.load(Relaxed), 0);
    client.telepathy.shutdown().await;
}

/// The room has no member yet and is not published, so only the shutdown can end it.
#[tokio::test(flavor = "multi_thread")]
async fn a_shutdown_while_the_microphone_of_a_room_opens_returns_at_once() {
    init_test_tracing();
    let microphone = OutputOpenGate::default();
    let devices = host().with_input_open_gate(microphone.clone());
    let microphones = Arc::clone(&devices.open_inputs);
    let client = build_client(
        shared_relay_map(),
        SecretKey::generate(),
        vec![],
        &CodecConfig::new(true, true, 5.0),
        devices,
        Heard::default(),
    )
    .await;
    let client = Arc::new(client);
    let join = tokio::spawn({
        let client = Arc::clone(&client);
        async move { client.telepathy.join_room(vec![]).await }
    });
    is_opening(&microphone).await;

    let shut_down = timeout(AT_ONCE, client.telepathy.shutdown()).await;
    let joined = timeout(AT_ONCE, join).await;
    let slot = client.telepathy.call_slot().current();
    microphone.release();

    assert!(shut_down.is_ok(), "the shutdown waited for the microphone");
    let joined = joined.expect("the join waited for the microphone").unwrap();
    assert_eq!(joined.unwrap(), None, "the room was never joined");
    assert_eq!(slot, CallSlotState::Idle);
    assert!(at_once(|| microphones.load(Relaxed) == 0).await);
}

/// The driver still hangs in the microphone of a room that was given up. The next room
/// waits behind it, and can be given up as well. With noise suppression the room does not
/// ask the microphone for its rate, so it waits where its controller starts.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_that_waits_behind_a_microphone_which_hangs_can_be_cancelled() {
    init_test_tracing();
    let microphone = OutputOpenGate::default();
    let devices = host().with_input_open_gate(microphone.clone());
    let client = build_client(
        shared_relay_map(),
        SecretKey::generate(),
        vec![],
        &CodecConfig::new(true, true, 5.0),
        devices,
        Heard::default(),
    )
    .await;
    client.telepathy.set_denoise(true);
    let client = Arc::new(client);
    let join = |operation: &CancellationToken| {
        let (client, operation) = (Arc::clone(&client), operation.clone());
        tokio::spawn(async move {
            let joining = client
                .telepathy
                .join_room_with_operation(vec![], &operation);
            joining.await
        })
    };
    let (first, second) = (CancellationToken::new(), CancellationToken::new());
    let first_join = join(&first);
    is_opening(&microphone).await;
    first.cancel();
    first_join.await.unwrap().unwrap();
    let second_join = join(&second);
    let waits = at_once(|| client.telepathy.call_slot().current() == CallSlotState::RoomCall);
    assert!(waits.await, "the second room did not start");

    second.cancel();
    let cancelled = timeout(AT_ONCE, second_join).await;
    let slot = client.telepathy.call_slot().current();
    microphone.release();

    let joined = cancelled.expect("the second room waited for the first microphone");
    assert_eq!(joined.unwrap().unwrap(), None);
    assert_eq!(slot, CallSlotState::Idle);
    client.telepathy.shutdown().await;
}
