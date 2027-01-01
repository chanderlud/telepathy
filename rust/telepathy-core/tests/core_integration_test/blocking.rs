//! Blocking a peer while it rings, talks to the user or shares a room with them.
use crate::harness::*;
use iroh::SecretKey;
use std::future::ready;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{AudioHost, MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};
use tokio::time::{sleep, timeout};

const BOUND: Duration = Duration::from_secs(10);

type Host = MockAudioHost<MockAudioInput, MockAudioOutput>;
type States = Arc<Mutex<Vec<CallState>>>;

struct Person {
    client: ClientHarness<Host>,
    contact: Contact,
    states: States,
}

impl Person {
    async fn new(key: SecretKey, contact: Contact, contacts: Vec<Contact>) -> Self {
        Self::with(key, contact, contacts, CallbackSpec::default()).await
    }

    async fn with(
        key: SecretKey,
        contact: Contact,
        contacts: Vec<Contact>,
        callbacks: CallbackSpec,
    ) -> Self {
        let states = States::default();
        let client = build_client_with(
            shared_relay_map(),
            key,
            contacts,
            &codec(),
            Host::default(),
            states.clone(),
            callbacks,
        )
        .await;
        Self {
            client,
            contact,
            states,
        }
    }

    async fn block(&self, other: &Person) {
        timeout(
            BOUND,
            self.client
                .telepathy
                .block_peer(other.contact.get_peer_id()),
        )
        .await
        .expect("the block returns");
    }

    /// The block returns only once the call is over, and leaves the frontend to say so.
    async fn assert_free_of(&self, other: &Person) {
        assert_slot_idle(&self.client);
        let peer = other.contact.get_peer_id();
        assert!(self.client.telepathy.session_id(&peer).await.is_none());
        let states = call_state_snapshot(&self.states);
        assert!(
            !states
                .iter()
                .any(|state| matches!(state, CallState::CallEnded(..))),
            "a block ends the call without an event: {states:?}"
        );
    }
}

fn codec() -> CodecConfig {
    CodecConfig::new(true, true, 5.0)
}

fn identity(nickname: &str) -> (SecretKey, Contact) {
    let key = SecretKey::generate();
    let contact = Contact::new(nickname.to_owned(), key.public().to_string()).unwrap();
    (key, contact)
}

fn assert_slot_idle<H>(client: &ClientHarness<H>)
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    assert_eq!(client.telepathy.call_slot().current(), CallSlotState::Idle);
}

/// Alice and Bob, who are connected.
async fn connected_pair(alice_callbacks: CallbackSpec) -> (Person, Person) {
    init_test_tracing();
    let (alice_key, alice) = identity("Alice Nakamura");
    let (bob_key, bob) = identity("Bób Ødegård");
    let bob_contacts = vec![alice.clone()];
    let alice = Person::with(alice_key, alice, vec![bob.clone()], alice_callbacks).await;
    let bob = Person::new(bob_key, bob, bob_contacts).await;
    bob.client.telepathy.start_session(&alice.contact).await;
    wait_for_sessions(&alice.client, &bob.contact, &bob.client, &alice.contact).await;
    (alice, bob)
}

async fn wait_for_call_end(states: &States, label: &str) {
    timeout(BOUND, async {
        while !call_state_snapshot(states)
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(..)))
        {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect(label);
}

async fn shut_down(people: &[&Person]) {
    for person in people {
        person.client.telepathy.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn blocking_a_caller_closes_its_prompt() {
    let prompts = PendingAcceptProbe::default();
    let (alice, bob) = connected_pair(CallbackSpec {
        accept_probe: Some(prompts.clone()),
        ..Default::default()
    })
    .await;
    bob.client
        .telepathy
        .start_call(&alice.contact)
        .await
        .expect("bob calls");
    prompts.wait_opened().await;

    alice.block(&bob).await;

    timeout(BOUND, prompts.wait_cancelled())
        .await
        .expect("the prompt closes");
    alice.assert_free_of(&bob).await;
    wait_for_call_end(&bob.states, "bob's call ends").await;
    shut_down(&[&alice, &bob]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn blocking_the_other_side_of_a_call_ends_it() {
    let (alice, bob) = connected_pair(CallbackSpec::default()).await;
    alice
        .client
        .telepathy
        .start_call(&bob.contact)
        .await
        .expect("alice calls");
    wait_for_connected(&alice.states, "alice").await;
    wait_for_connected(&bob.states, "bob").await;

    alice.block(&bob).await;

    alice.assert_free_of(&bob).await;
    wait_for_call_end(&bob.states, "bob's call ends").await;
    let call = alice.client.telepathy.start_call(&bob.contact).await;
    assert!(call.is_err(), "a blocked peer cannot be called: {call:?}");
    shut_down(&[&alice, &bob]).await;
}

/// Bob answered Alice's call on the session he dialed, and Alice holds his answer for a
/// dial of her own that would replace that session. Bob is in the call when she blocks
/// him, and he would hold a call whose session only stopped for ten seconds.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_24_blocking_a_callee_whose_answer_is_held_ends_its_call_at_once() {
    init_test_tracing();
    // The dial of the lower key wins a collision.
    let ((alice_key, alice), (bob_key, bob)) = loop {
        let (alice, bob) = (identity("Alice Nakamura"), identity("Bób Ødegård"));
        if alice.1.get_peer_id() < bob.1.get_peer_id() {
            break (alice, bob);
        }
    };
    let bob_contacts = vec![alice.clone()];
    let alice = Person::new(alice_key, alice, vec![bob.clone()]).await;
    let bob = Person::new(bob_key, bob, bob_contacts).await;
    let (alice_id, bob_id) = (alice.contact.get_peer_id(), bob.contact.get_peer_id());
    let alices_dial = &alice.client.session_status_probe;
    alices_dial.park_connecting();
    alice.client.telepathy.start_session(&bob.contact).await;
    alices_dial
        .wait_for(bob_id.as_bytes(), SessionStatus::Connecting)
        .await;
    bob.client.telepathy.start_session(&alice.contact).await;
    timeout(BOUND, async {
        while alice.client.telepathy.session_id(&bob_id).await.is_none()
            || bob.client.telepathy.session_id(&alice_id).await.is_none()
        {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("bob's dial lands");
    alice
        .client
        .telepathy
        .start_call(&bob.contact)
        .await
        .expect("alice calls");
    wait_for_log_line(
        &["hello_ack_held_for_winning_dial", &bob_id.to_string()],
        "alice holds bob's answer",
    )
    .await;
    wait_for_connected(&bob.states, "bob").await;

    alice.block(&bob).await;

    let bobs_slot = bob.client.telepathy.call_slot();
    timeout(BOUND, async {
        while bobs_slot.current() == CallSlotState::ActiveDirect {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("bob's call stops");
    let after_the_call = bobs_slot.current();
    alice.assert_free_of(&bob).await;
    alices_dial.release_connecting();
    shut_down(&[&alice, &bob]).await;

    assert_eq!(
        after_the_call,
        CallSlotState::Idle,
        "bob waits for a call that cannot come again"
    );
    let hung_up =
        |state: &CallState| matches!(state, CallState::CallEnded(text, true) if text.is_empty());
    let states = call_state_snapshot(&bob.states);
    assert!(
        states.iter().any(hung_up),
        "bob hears a hang-up: {states:?}"
    );
}

/// Bob and Carol are not Alice's contacts. She meets them in the room only.
#[tokio::test(flavor = "multi_thread")]
async fn blocking_a_room_member_leaves_that_room_and_no_other() {
    init_test_tracing();
    let (alice_key, alice) = identity("Alice Nakamura");
    let (bob_key, bob) = identity("Bób Ødegård");
    let (carol_key, carol) = identity("Carol Adébáyò");
    let (dave_key, dave) = identity("Dave Kim");
    let alice = Person::new(alice_key, alice, Vec::new()).await;
    let bob = Person::new(bob_key, bob, Vec::new()).await;
    let carol = Person::new(carol_key, carol, Vec::new()).await;
    let dave = Person::new(dave_key, dave, Vec::new()).await;
    let room: Vec<_> = [&alice, &bob, &carol]
        .map(|person| person.contact.peer_id())
        .to_vec();
    for person in [&alice, &bob, &carol] {
        let joined = person.client.telepathy.join_room(room.clone()).await;
        joined.expect("everyone joins").expect("not cancelled");
    }
    for person in [&alice, &bob, &carol] {
        for member in room.iter().filter(|id| **id != person.contact.peer_id()) {
            timeout(BOUND, wait_for_room_join_count(&person.states, member, 1))
                .await
                .expect("all three meet");
        }
    }

    alice.block(&dave).await;
    assert_eq!(
        alice.client.telepathy.call_slot().current(),
        CallSlotState::RoomCall,
        "dave is not in this room"
    );

    alice.block(&bob).await;

    alice.assert_free_of(&bob).await;
    assert!(
        alice
            .client
            .telepathy
            .current_room_generation()
            .await
            .is_none()
    );
    for person in [&bob, &carol] {
        let alice = alice.contact.peer_id();
        timeout(BOUND, wait_for_room_leave_count(&person.states, &alice, 1))
            .await
            .expect("the others see alice leave");
        assert_eq!(
            person.client.telepathy.call_slot().current(),
            CallSlotState::RoomCall,
            "the others stay in the room"
        );
    }
    let rejoin = alice.client.telepathy.join_room(room).await;
    assert!(rejoin.is_err(), "the room still lists bob: {rejoin:?}");
    let without_bob = [&alice, &carol].map(|person| person.contact.peer_id());
    alice
        .client
        .telepathy
        .join_room(without_bob.to_vec())
        .await
        .expect("a room without bob is open to alice");
    shut_down(&[&alice, &bob, &carol, &dave]).await;
}

/// The join holds the slot and has not published its room yet.
#[tokio::test(flavor = "multi_thread")]
async fn blocking_a_member_during_the_join_cancels_it() {
    init_test_tracing();
    let (key, alice) = identity("Alice Nakamura");
    let (_, bob) = identity("Bób Ødegård");
    let states = States::default();
    let devices = DeviceSelectionProbe::default();
    let setup = InputSampleRateGate::default();
    let host = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
        .with_device_selection_probe(devices.clone())
        .with_input_sample_rate_gate(setup.clone());
    let client = Arc::new(
        build_client(
            shared_relay_map(),
            key,
            Vec::new(),
            &codec(),
            host,
            states.clone(),
        )
        .await,
    );
    let microphone = Some(MOCK_DEVICE_ID.to_string());
    client.telepathy.set_input_device(microphone).await.unwrap();
    let join = tokio::spawn({
        let client = Arc::clone(&client);
        let members = vec![alice.peer_id(), bob.peer_id()];
        async move { client.telepathy.join_room(members).await }
    });
    devices
        .wait_for(DeviceSelectionOperation::InputSampleRate, MOCK_DEVICE_ID, 1)
        .await;

    // The first poll cancels the join. The block then waits for the slot, which the parked
    // join frees once the gate opens.
    let mut block = pin!(client.telepathy.block_peer(bob.get_peer_id()));
    tokio::select! {
        biased;
        _ = &mut block => panic!("the join still holds the slot"),
        _ = ready(()) => {}
    }
    setup.release();

    timeout(BOUND, block).await.expect("the block returns");
    let joined = timeout(BOUND, join).await.expect("the join ends").unwrap();
    assert!(
        !matches!(joined, Ok(Some(_))),
        "the join must not succeed: {joined:?}"
    );
    assert_slot_idle(&client);
    assert!(client.telepathy.current_room_generation().await.is_none());
    let states = call_state_snapshot(&states);
    assert!(states.is_empty(), "no room was ever shown: {states:?}");
    client.telepathy.shutdown().await;
}
