pub(super) mod tone_devices;

use self::tone_devices::{HEADSET, HEADSET_RATE, TONE_HZ, ToneDevices, driver_entered, recording};
use crate::harness::{
    ClientHarness, DEFAULT_SAMPLE_RATE, OutputOpenGate, PendingAcceptProbe, RoomEventKind,
    STALE_INPUT_DEVICE_ID, STALE_OUTPUT_DEVICE_ID, assert_room_event_sequence,
    build_client_with_accept_probe, call_state_snapshot, init_test_tracing, shared_relay_map,
    wait_for_call_ended_contains, wait_for_initial_sessions, wait_for_room_join_count,
    wait_for_sessions,
};
use iroh::SecretKey;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact};
use tokio::time::timeout;

const HEADSET_PITCH: f64 = 660.0;
const CAROL_PITCH: f64 = 550.0;

type CallStates = Arc<Mutex<Vec<CallState>>>;

struct Participant {
    client: ClientHarness<ToneDevices>,
    contact: Contact,
    devices: ToneDevices,
    states: CallStates,
    accepting: PendingAcceptProbe,
}

impl Participant {
    async fn start(
        key: SecretKey,
        contact: Contact,
        contacts: Vec<Contact>,
        devices: ToneDevices,
    ) -> Self {
        let codec = CodecConfig::new(false, false, 5.0);
        let states = CallStates::default();
        let accepting = PendingAcceptProbe::default();
        let client = build_client_with_accept_probe(
            shared_relay_map(),
            key,
            contacts,
            &codec,
            devices.clone(),
            states.clone(),
            accepting.clone(),
        )
        .await;
        client.telepathy.set_denoise(false);
        Self {
            client,
            contact,
            devices,
            states,
            accepting,
        }
    }

    async fn call(&self, other: &Self, nth: usize) {
        self.client
            .telepathy
            .start_call(&other.contact)
            .await
            .unwrap();
        other.accepting.wait_opened_count(nth).await;
        other.accepting.accept();
    }

    fn peer_id(&self) -> String {
        self.contact.get_peer_id().to_string()
    }
}

async fn pair(
    alice_devices: ToneDevices,
    additional_contacts: &[Contact],
) -> (Participant, Participant) {
    init_test_tracing();
    let (alice_key, bob_key) = (SecretKey::generate(), SecretKey::generate());
    let alice_contact = contact("Nomvula Dlamini", &alice_key);
    let bob_contact = contact("Øyvind Sæther", &bob_key);
    let contacts = |other| {
        std::iter::once(other)
            .chain(additional_contacts.iter().cloned())
            .collect()
    };
    let alice = Participant::start(
        alice_key,
        alice_contact.clone(),
        contacts(bob_contact.clone()),
        alice_devices,
    )
    .await;
    let bob = Participant::start(
        bob_key,
        bob_contact,
        contacts(alice_contact),
        ToneDevices::default(),
    )
    .await;
    alice.client.telepathy.start_session(&bob.contact).await;
    wait_for_initial_sessions(&alice.client, &bob.contact, &bob.client, &alice.contact).await;
    (alice, bob)
}

fn contact(name: &str, key: &SecretKey) -> Contact {
    Contact::new(name.to_string(), key.public().to_string()).unwrap()
}

fn headset() -> Option<String> {
    Some(HEADSET.to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn direct_call_switches_both_devices_and_keeps_them_after_rejection() {
    let (alice, bob) = pair(
        ToneDevices {
            headset_pitch: HEADSET_PITCH,
            ..Default::default()
        },
        &[],
    )
    .await;
    let caller = &alice.client.telepathy;
    let callee = &bob.client.telepathy;
    alice.call(&bob, 1).await;
    let alice_speaker = recording(&alice.devices.speaker, 0).await;
    let bob_speaker = recording(&bob.devices.speaker, 0).await;
    tokio::join!(
        alice_speaker.expect_pitch(0, TONE_HZ),
        bob_speaker.expect_pitch(0, TONE_HZ)
    );
    let call_a = caller.call_slot().snapshot();
    let call_b = callee.call_slot().snapshot();

    caller.set_input_device(headset()).await.unwrap();
    bob_speaker
        .expect_pitch(bob_speaker.mark(), HEADSET_PITCH)
        .await;
    caller.set_output_device(headset()).await.unwrap();
    let headphones = recording(&alice.devices.headphones, 0).await;
    headphones.expect_pitch(0, TONE_HZ).await;

    for result in [
        caller
            .set_input_device(Some(STALE_INPUT_DEVICE_ID.into()))
            .await,
        caller
            .set_output_device(Some(STALE_OUTPUT_DEVICE_ID.into()))
            .await,
    ] {
        let error = result.expect_err("a disconnected device cannot replace a working stream");
        assert!(error.to_string().contains("device not found"), "{error}");
    }
    tokio::join!(
        headphones.expect_pitch(headphones.mark(), TONE_HZ),
        bob_speaker.expect_pitch(bob_speaker.mark(), HEADSET_PITCH),
    );
    assert_eq!(caller.call_slot().snapshot(), call_a);
    assert_eq!(callee.call_slot().snapshot(), call_b);

    caller.end_call().await;
    wait_for_call_ended_contains(&bob.states, "", true, "remote hang-up").await;
    alice.call(&bob, 2).await;
    let alice_next = recording(&alice.devices.headphones, 1).await;
    let bob_next = recording(&bob.devices.speaker, 1).await;
    tokio::join!(
        alice_next.expect_pitch(0, TONE_HZ),
        bob_next.expect_pitch(0, HEADSET_PITCH),
    );
    assert_eq!(
        alice.devices.opened_inputs.snapshot(),
        [
            (None, DEFAULT_SAMPLE_RATE),
            (headset(), HEADSET_RATE),
            (headset(), HEADSET_RATE),
        ]
    );
    caller.shutdown().await;
    callee.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_switch_reaches_every_connected_member() {
    let carol_key = SecretKey::generate();
    let carol_contact = contact("Mei Lin", &carol_key);
    let (alice, bob) = pair(
        ToneDevices {
            default_pitch: 330.0,
            headset_pitch: HEADSET_PITCH,
            ..Default::default()
        },
        std::slice::from_ref(&carol_contact),
    )
    .await;
    let carol = Participant::start(
        carol_key,
        carol_contact,
        vec![alice.contact.clone(), bob.contact.clone()],
        ToneDevices {
            default_pitch: CAROL_PITCH,
            ..Default::default()
        },
    )
    .await;
    let mut members = vec![alice.peer_id(), bob.peer_id(), carol.peer_id()];
    members.sort();
    carol.client.telepathy.start_session(&alice.contact).await;
    carol.client.telepathy.start_session(&bob.contact).await;
    wait_for_sessions(&carol.client, &alice.contact, &alice.client, &carol.contact).await;
    wait_for_sessions(&carol.client, &bob.contact, &bob.client, &carol.contact).await;
    for participant in [&alice, &bob, &carol] {
        participant
            .client
            .telepathy
            .join_room(members.clone())
            .await
            .unwrap();
    }
    let (bob_id, carol_id) = (bob.peer_id(), carol.peer_id());
    tokio::join!(
        wait_for_room_join_count(&alice.states, &bob_id, 1),
        wait_for_room_join_count(&alice.states, &carol_id, 1),
    );
    let host = &alice.client.telepathy;
    let room = host.call_slot().snapshot();
    assert_eq!(room.state, CallSlotState::RoomCall);

    host.set_input_device(headset()).await.unwrap();
    host.set_output_device(headset()).await.unwrap();

    // The two output streams can open in either peer order.
    let alice_first = recording(&alice.devices.headphones, 0).await;
    let alice_second = recording(&alice.devices.headphones, 1).await;
    let bob_first = recording(&bob.devices.speaker, 0).await;
    let bob_second = recording(&bob.devices.speaker, 1).await;
    let carol_first = recording(&carol.devices.speaker, 0).await;
    let carol_second = recording(&carol.devices.speaker, 1).await;
    let (a1, a2, b1, b2, c1, c2) = tokio::join!(
        alice_first.expect_pitch_from(0, &[TONE_HZ, CAROL_PITCH]),
        alice_second.expect_pitch_from(0, &[TONE_HZ, CAROL_PITCH]),
        bob_first.expect_pitch_from(bob_first.mark(), &[HEADSET_PITCH, CAROL_PITCH]),
        bob_second.expect_pitch_from(bob_second.mark(), &[HEADSET_PITCH, CAROL_PITCH]),
        carol_first.expect_pitch_from(carol_first.mark(), &[HEADSET_PITCH, TONE_HZ]),
        carol_second.expect_pitch_from(carol_second.mark(), &[HEADSET_PITCH, TONE_HZ]),
    );
    assert_ne!(a1, a2, "both room members should play on the new speakers");
    assert_ne!(b1, b2, "Bob should hear the new microphone and Carol");
    assert_ne!(c1, c2, "Carol should hear the new microphone and Bob");
    assert_eq!(host.call_slot().snapshot(), room);
    for (listener, peer) in [
        (&alice, &bob),
        (&alice, &carol),
        (&bob, &alice),
        (&carol, &alice),
    ] {
        assert_room_event_sequence(
            &call_state_snapshot(&listener.states),
            &peer.peer_id(),
            [RoomEventKind::Join],
        );
    }
    for participant in [&alice, &bob, &carol] {
        participant.client.telepathy.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn hangup_releases_the_call_while_a_replacement_speaker_opens() {
    let gate = OutputOpenGate::default();
    let (alice, bob) = pair(
        ToneDevices {
            headset_output_gate: Some(gate.clone()),
            ..Default::default()
        },
        &[],
    )
    .await;
    let caller = &alice.client.telepathy;
    alice.call(&bob, 1).await;
    let alice_speaker = recording(&alice.devices.speaker, 0).await;
    alice_speaker.expect_pitch(0, TONE_HZ).await;

    let mut selection = tokio::spawn({
        let caller = caller.clone();
        async move { caller.set_output_device(headset()).await }
    });
    driver_entered(&gate).await;
    let bound = Duration::from_secs(3);
    let (hung_up, remote_ended, selection) = tokio::join!(
        timeout(bound, caller.end_call()),
        timeout(
            bound,
            wait_for_call_ended_contains(&bob.states, "", true, "remote hang-up")
        ),
        timeout(bound, &mut selection),
    );
    let state = caller.call_slot().current();
    gate.release();

    assert!(hung_up.is_ok(), "hang-up waited for the replacement driver");
    assert!(remote_ended.is_ok(), "the peer is still in the call");
    assert!(
        call_state_snapshot(&bob.states)
            .iter()
            .any(|state| matches!(
                state, CallState::CallEnded(message, true) if message.is_empty()
            ))
    );
    assert_eq!(state, CallSlotState::Idle);
    let _ = selection
        .expect("the selection waited for the driver")
        .unwrap();

    caller.set_output_device(None).await.unwrap();
    alice.call(&bob, 2).await;
    recording(&alice.devices.speaker, 1)
        .await
        .expect_pitch(0, TONE_HZ)
        .await;
    assert_eq!(recording(&alice.devices.headphones, 0).await.mark(), 0);
    caller.shutdown().await;
    bob.client.telepathy.shutdown().await;
}
