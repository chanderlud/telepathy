//! CALL-04: every call has an id. Its events name it, and ending a call by id ends no other.

use crate::common::{
    CallbackSpec, ClientHarness, DEFAULT_SAMPLE_RATE, PendingAcceptProbe, build_client_with,
    init_test_tracing, shared_relay_map, wait_for_initial_sessions, wait_for_slot_idle,
};
use crate::signals::EventLog;
use iroh::SecretKey;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact};

type Events = EventLog<(u32, CallState)>;

struct Client {
    harness: ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    events: Events,
    prompts: PendingAcceptProbe,
}

async fn client(key: SecretKey, contact: &Contact) -> Client {
    let (events, prompts) = (Events::default(), PendingAcceptProbe::default());
    let host = MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    );
    let harness = build_client_with(
        shared_relay_map(),
        key,
        vec![contact.clone()],
        &CodecConfig::new(true, true, 5.0),
        host,
        Arc::default(),
        CallbackSpec {
            accept_probe: Some(prompts.clone()),
            call_events: events.clone(),
            ..Default::default()
        },
    )
    .await;
    Client {
        harness,
        events,
        prompts,
    }
}

impl Client {
    fn slot(&self) -> CallSlotState {
        self.harness.telepathy.call_slot().snapshot().state
    }

    /// Waits for one event past the first `heard` and returns it.
    async fn next_event(&self, heard: usize) -> (u32, CallState) {
        assert!(self.events.wait_for_len(heard + 1).await);
        let events = self.events.snapshot();
        assert_eq!(events.len(), heard + 1, "one event at a time: {events:?}");
        events[heard].clone()
    }

    async fn connects(&self, id: u32, heard: usize) {
        let event = self.next_event(heard).await;
        assert!(
            matches!(event, (call, CallState::Connected) if call == id),
            "call {id} connects: {event:?}"
        );
    }

    async fn ends(&self, id: u32, heard: usize) {
        let event = self.next_event(heard).await;
        assert!(
            matches!(event, (call, CallState::CallEnded(..)) if call == id),
            "call {id} ends: {event:?}"
        );
    }
}

/// Alice calls Bob, who accepts. Returns each side's id of the call.
async fn call(alice: &Client, bob: &Client, bob_contact: &Contact, prompt: usize) -> (u32, u32) {
    let started = alice.harness.telepathy.start_call(bob_contact).await;
    bob.prompts.wait_opened_count(prompt).await;
    bob.prompts.accept();
    (
        started.unwrap().expect("nothing cancelled the start"),
        bob.prompts.latest.load(Relaxed),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn call_04_events_and_hang_ups_name_their_call() {
    init_test_tracing();
    let (alice_key, bob_key) = (SecretKey::generate(), SecretKey::generate());
    let alice_contact = Contact::new("Zoë".into(), alice_key.public().to_string()).unwrap();
    let bob_contact = Contact::new("Müller, Jörg".into(), bob_key.public().to_string()).unwrap();
    let alice = client(alice_key, &bob_contact).await;
    let bob = client(bob_key, &alice_contact).await;
    alice.harness.telepathy.start_session(&bob_contact).await;
    wait_for_initial_sessions(&alice.harness, &bob_contact, &bob.harness, &alice_contact).await;

    // The callee hangs up, so the caller hears of the end.
    let (first, first_prompt) = call(&alice, &bob, &bob_contact, 1).await;
    alice.connects(first, 0).await;
    bob.connects(first_prompt, 0).await;
    bob.harness.telepathy.end_call_with_id(first_prompt).await;
    alice.ends(first, 1).await;
    wait_for_slot_idle(&alice.harness, "Bob").await;
    wait_for_slot_idle(&bob.harness, "Alice").await;

    // Hang-ups that were meant for the first call arrive during the second.
    let (second, second_prompt) = call(&alice, &bob, &bob_contact, 2).await;
    assert!(second > first, "the frontend tells old calls by their id");
    assert!(second_prompt > first_prompt);
    alice.connects(second, 2).await;
    bob.connects(second_prompt, 1).await;
    alice.harness.telepathy.end_call_with_id(first).await;
    bob.harness.telepathy.end_call_with_id(first_prompt).await;
    assert_eq!(alice.slot(), CallSlotState::ActiveDirect);
    assert_eq!(bob.slot(), CallSlotState::ActiveDirect);

    alice.harness.telepathy.end_call_with_id(second).await;
    bob.ends(second_prompt, 2).await;
    wait_for_slot_idle(&alice.harness, "Bob").await;
    assert_eq!(alice.events.len(), 3, "a hang-up is not reported back");
    alice.harness.telepathy.shutdown().await;
    bob.harness.telepathy.shutdown().await;
}
