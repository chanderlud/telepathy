use crate::common::{
    CallbackCapturingAudioHost, CallbackSpec, ClientHarness, DEFAULT_SAMPLE_RATE,
    DeviceSelectionOperation, DeviceSelectionProbe, InputSampleRateGate, MOCK_DEVICE_ID,
    ManagerLifecycle, OutputOpenGate, PendingAcceptProbe, RoomEventKind, StreamErrorProbe,
    TwoClientShutdownGuard, assert_call_slot_idle, assert_room_event_sequence,
    assert_room_rejoin_sequence, assert_slot_remains_outside_direct_call_states, build_client,
    build_client_with, build_client_with_accept_probe, call_state_snapshot, init_test_tracing,
    log_lines_containing, room_join_count, room_leave_count, shared_address_lookup,
    shared_relay_map, simulated_stream_error, sorted_room_members, wait_for_call_ended_contains,
    wait_for_connected, wait_for_initial_sessions, wait_for_log_line, wait_for_log_line_count,
    wait_for_no_extra_room_leave, wait_for_room_join_count, wait_for_room_leave_count,
    wait_for_sessions, wait_for_slot_idle, wait_for_slot_room_call, wait_for_stable_session_pair,
};
use crate::signals::Gate;

use crate::scripted_peer::{
    ScriptedControl, ScriptedFrame, ScriptedPeer, bind_scripted_peer, open_scripted_session_with,
};
use futures_util::{SinkExt, StreamExt};
use iroh::{EndpointAddr, PublicKey, SecretKey};
use speedy::{Readable, Writable};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

/// Each round shifts the second offer by another 500 microseconds.
const CROSSING_ROUNDS: u64 = 12;

/// The largest room, counting the local user (`room::MAX_ROOM_MEMBERS`).
const MAX_ROOM_MEMBERS: usize = 256;

/// Two real apps with a live session. A sorts first, so it yields when offers cross.
struct TwoApps {
    a: ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    b: ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    contact_a: Contact,
    contact_b: Contact,
    states_a: Arc<Mutex<Vec<CallState>>>,
    states_b: Arc<Mutex<Vec<CallState>>>,
}

impl TwoApps {
    async fn connected() -> Self {
        init_test_tracing();
        let (key_a, key_b) = loop {
            let keys = (SecretKey::generate(), SecretKey::generate());
            if keys.0.public() < keys.1.public() {
                break keys;
            }
        };
        let contact_a = Contact::new("Amara Okafor".into(), key_a.public().to_string()).unwrap();
        let contact_b = Contact::new("Björn Åkesson".into(), key_b.public().to_string()).unwrap();
        let states_a = Arc::new(Mutex::new(Vec::new()));
        let states_b = Arc::new(Mutex::new(Vec::new()));
        let host = || {
            MockAudioHost::new(
                MockAudioInput::default(),
                DEFAULT_SAMPLE_RATE,
                MockAudioOutput,
                DEFAULT_SAMPLE_RATE,
            )
        };
        let codec_config = CodecConfig::new(true, true, 5.0);
        let a = build_client(
            shared_relay_map(),
            key_a,
            vec![contact_b.clone()],
            &codec_config,
            host(),
            states_a.clone(),
        )
        .await;
        let b = build_client(
            shared_relay_map(),
            key_b,
            vec![contact_a.clone()],
            &codec_config,
            host(),
            states_b.clone(),
        )
        .await;
        a.telepathy.start_session(&contact_b).await;
        wait_for_sessions(&a, &contact_b, &b, &contact_a).await;
        Self {
            a,
            b,
            contact_a,
            contact_b,
            states_a,
            states_b,
        }
    }

    fn slots(&self) -> (CallSlotState, CallSlotState) {
        (
            self.a.telepathy.call_slot().snapshot().state,
            self.b.telepathy.call_slot().snapshot().state,
        )
    }

    /// Ends whatever the round started on both sides.
    async fn end_round(&self) {
        tokio::join!(self.a.telepathy.end_call(), self.b.telepathy.end_call());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while self.slots() != (CallSlotState::Idle, CallSlotState::Idle) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the round never ended: {:?}",
                self.slots()
            );
            sleep(Duration::from_millis(20)).await;
        }
        sleep(Duration::from_millis(50)).await;
        self.states_a.lock().unwrap().clear();
        self.states_b.lock().unwrap().clear();
    }

    async fn shut_down(self) {
        self.a.telepathy.shutdown().await;
        self.b.telepathy.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_incoming_prompt_transport_stop_releases_slot_before_room_join() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("timeout-caller-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("timeout-callee-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let accept_probe_b = PendingAcceptProbe::default();
    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    let client_b = build_client_with(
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
        Arc::new(Mutex::new(Vec::new())),
        CallbackSpec {
            accept_probe: Some(accept_probe_b.clone()),
            ..Default::default()
        },
    )
    .await;
    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    client_a.telepathy.start_session(&contact_b).await;
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("caller should start direct call");
    accept_probe_b.wait_opened().await;

    let callee_session = client_b.telepathy.session_id(&peer_a).await.unwrap();
    let pending = client_b.telepathy.call_slot().snapshot();
    assert_eq!(pending.state, CallSlotState::PendingIncoming);
    assert_eq!(pending.direct_peer, Some(peer_a));

    // Shut down the caller while its offer is still in the platform prompt.
    client_a.telepathy.shutdown().await;
    accept_probe_b.wait_cancelled().await;

    client_b
        .telepathy
        .join_room(vec![])
        .await
        .expect("callee should immediately enter a room after stale incoming call stops");
    wait_for_slot_room_call(&client_b, "callee after stale incoming stop").await;

    wait_for_log_line(
        &["session_cleaned_up", &callee_session.to_string()],
        "the original callee transport must finish after the caller shuts down",
    )
    .await;
    assert_eq!(client_b.telepathy.session_id(&peer_a).await, None);
    assert_eq!(accept_probe_b.opened.load(Relaxed), 1);

    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_b, &peer_a.to_string()).await;
    shutdown_guard.disarm();
    client_b.telepathy.shutdown().await;
}

/// Alice leaves the room and joins it again while Bob's speaker for her still opens. His
/// session reads her goodbye and answers her next offer, so she has him back with the
/// speaker still held. Bob then hangs up and joins again as well.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_left_while_its_speaker_opened_is_answered_when_it_joins_again() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new(
        "stale-goodbye-alice".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new("stale-goodbye-bob".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id().to_string();
    let members = sorted_room_members(&contact_a, &contact_b);

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let output_gate_b = OutputOpenGate::default();

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
            .with_output_open_gate(output_gate_b.clone()),
        call_states_b.clone(),
    )
    .await;
    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    let (join_a, join_b) = tokio::join!(
        client_a.telepathy.join_room(members.clone()),
        client_b.telepathy.join_room(members.clone()),
    );
    join_a.expect("alice should join the initial room");
    join_b.expect("bob should join the initial room");
    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;
    let entered = output_gate_b.clone();
    tokio::task::spawn_blocking(move || entered.wait_until_entered())
        .await
        .unwrap();

    // Alice's session must finish her first handshake before she rejoins. Its next idle
    // wait shows that.
    let alice_idle_markers = &["session_waiting_for_event", &peer_b];
    let alice_idle_count = log_lines_containing(alice_idle_markers).len();
    client_a.telepathy.end_call().await;
    wait_for_log_line_count(
        alice_idle_markers,
        alice_idle_count + 1,
        "alice's session must return to idle after her gen-1 handshake teardown",
    )
    .await;

    client_a
        .telepathy
        .join_room(members.clone())
        .await
        .expect("alice should immediately rejoin after ending the room");
    // Bob's room is the one she left, and his session answers for it.
    wait_for_room_join_count(&call_states_a, &peer_b, 2).await;

    // The controller hears the hang-up while the speaker still opens, before it admits
    // the leg.
    tokio::time::timeout(Duration::from_secs(10), client_b.telepathy.end_call())
        .await
        .expect("bob's end_call returns while his speaker still opens");
    output_gate_b.release();
    client_b
        .telepathy
        .join_room(members)
        .await
        .expect("bob should immediately rejoin after ending the room");

    wait_for_room_join_count(&call_states_a, &peer_b, 3).await;
    // Bob's first room admitted none of Alice's legs, because its speaker never opened,
    // so his only RoomJoin for her comes from his second room.
    wait_for_room_join_count(&call_states_b, &peer_a, 1).await;

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// A bare start permit names no pending outgoing call. It must not dial Alice as a direct
/// call after the hang-up, however briefly, or block the next join.
#[tokio::test(flavor = "multi_thread")]
async fn aborted_room_admission_discards_latched_start_call_permit() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("Amélie Laurent".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("Björn Ødegaard".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id().to_string();
    let members = sorted_room_members(&contact_a, &contact_b);

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let output_gate_b = OutputOpenGate::default();

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
            .with_output_open_gate(output_gate_b.clone()),
        call_states_b.clone(),
    )
    .await;
    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    let (join_a, join_b) = tokio::join!(
        client_a.telepathy.join_room(members.clone()),
        client_b.telepathy.join_room(members.clone()),
    );
    join_a.expect("alice should join the room");
    join_b.expect("bob should join the room");
    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;
    // Bob's controller waits for the speaker before it admits the leg, so Bob's
    // session handshake is waiting on admission.
    let entered = output_gate_b.clone();
    tokio::task::spawn_blocking(move || entered.wait_until_entered())
        .await
        .unwrap();

    let b_session_for_a = client_b
        .telepathy
        .session(&contact_a.get_peer_id())
        .await
        .expect("bob should have a session for alice while in the room");
    b_session_for_a.start_call.notify_one();
    // Every acquisition bumps the generation and a release keeps it, so an unchanged one
    // also rules out a dial too brief for the state sampler to see.
    let room_slot_b = client_b.telepathy.call_slot().snapshot();
    assert_eq!(room_slot_b.state, CallSlotState::RoomCall);

    tokio::time::timeout(Duration::from_secs(10), client_b.telepathy.end_call())
        .await
        .expect("bob's end_call returns while his speaker still opens");
    output_gate_b.release();

    assert_slot_remains_outside_direct_call_states(
        &client_b,
        &contact_a.get_peer_id(),
        "bob",
        Duration::from_secs(2),
    )
    .await;
    let idle_slot_b = client_b.telepathy.call_slot().snapshot();
    assert_eq!(
        (idle_slot_b.state, idle_slot_b.generation),
        (CallSlotState::Idle, room_slot_b.generation),
        "nothing may claim bob's slot after he abandons the room; \
         room={room_slot_b:?} after={idle_slot_b:?}"
    );
    let states_b = call_state_snapshot(&call_states_b);
    assert!(
        !states_b
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(..))),
        "bob must not dial alice directly after abandoning the room admission; \
         got states={states_b:?}"
    );

    client_b
        .telepathy
        .join_room(members)
        .await
        .expect("bob should rejoin once his abandoned room has released the slot");
    // Bob's first admission was abandoned before RoomJoin, so his only
    // RoomJoin for alice comes from the rejoin.
    wait_for_room_join_count(&call_states_b, &peer_a, 1).await;
    wait_for_room_join_count(&call_states_a, &peer_b, 2).await;

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_room_join_before_acquisition_leaves_slot_idle() {
    init_test_tracing();
    let client = build_client(
        shared_relay_map(),
        SecretKey::generate(),
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    let cancelled = CancellationToken::new();
    cancelled.cancel();

    client
        .telepathy
        .join_room_with_operation(vec![], &cancelled)
        .await
        .expect("a cancelled room operation is a successful no-op");

    assert_call_slot_idle(
        &client,
        "cancelling before room acquisition must leave the slot idle",
    );
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_room_join_after_acquisition_does_not_publish_or_promote_room() {
    init_test_tracing();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let device_probe = DeviceSelectionProbe::default();
    let setup_gate = InputSampleRateGate::default();
    let host = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
        .with_device_selection_probe(device_probe.clone())
        .with_input_sample_rate_gate(setup_gate.clone());
    let client = build_client(
        shared_relay_map(),
        SecretKey::generate(),
        vec![],
        &CodecConfig::new(true, true, 5.0),
        host,
        call_states.clone(),
    )
    .await;
    client
        .telepathy
        .set_input_device(Some(MOCK_DEVICE_ID.to_string()))
        .await;

    let operation = CancellationToken::new();
    let cancel_after_setup_starts = {
        let device_probe = device_probe.clone();
        let operation = operation.clone();
        let setup_gate = setup_gate.clone();
        tokio::spawn(async move {
            device_probe
                .wait_for(DeviceSelectionOperation::InputSampleRate, MOCK_DEVICE_ID, 1)
                .await;
            operation.cancel();
            setup_gate.release();
        })
    };

    client
        .telepathy
        .join_room_with_operation(vec![], &operation)
        .await
        .expect("cancelled room join should complete without error");
    cancel_after_setup_starts
        .await
        .expect("setup cancellation task should finish");

    let states = call_state_snapshot(&call_states);
    let published_room = client.telepathy.current_room_generation().await.is_some();
    let cancelled_slot = client.telepathy.call_slot().snapshot();
    let promoted = states
        .iter()
        .any(|state| matches!(state, CallState::Waiting | CallState::Connected));
    if published_room
        || cancelled_slot.state != telepathy_core::internal::call::slot::CallSlotState::Idle
        || promoted
    {
        client.telepathy.end_call().await;
        client.telepathy.shutdown().await;
    }
    assert!(
        !promoted,
        "cancelled room join must not publish Waiting or Connected; states={states:?}"
    );
    assert!(
        !published_room,
        "cancelled room join must leave room_state unpublished"
    );
    assert_eq!(
        cancelled_slot.state,
        telepathy_core::internal::call::slot::CallSlotState::Idle,
        "cancelled room join after setup must release RoomCall ownership; slot={cancelled_slot:?}"
    );

    client
        .telepathy
        .join_room(vec![])
        .await
        .expect("fresh room join should acquire ownership after cancellation cleanup");
    wait_for_slot_room_call(&client, "fresh room join after cancelled setup").await;
    assert!(
        client.telepathy.current_room_generation().await.is_some(),
        "fresh room join should publish a new room_state"
    );

    client.telepathy.end_call().await;
    assert_call_slot_idle(
        &client,
        "fresh room retry should release ownership on end_call",
    );
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_room_join_while_queuing_members_resolves_and_tears_down() {
    init_test_tracing();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let waiting = Gate::default();
    let (identity, member) = loop {
        let member = SecretKey::generate().public();
        let identity = SecretKey::generate();
        if identity.public() < member {
            break (identity, member);
        }
    };
    // A dial that fails would queue Inactive behind the parked Connecting, and the room's
    // Waiting hands it over. The member is there and never answers.
    let relay_map = shared_relay_map();
    let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    shared_address_lookup()
        .add_endpoint_info(EndpointAddr::new(member).with_ip_addr(socket.local_addr().unwrap()));
    let client = build_client_with(
        relay_map,
        identity,
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states.clone(),
        CallbackSpec {
            waiting_gate: Some(waiting.clone()),
            ..Default::default()
        },
    )
    .await;

    // Park a real member dial while the published controller is delivering
    // Waiting. Cancellation must clear ownership while both callbacks are parked.
    client.session_status_probe.park_connecting();
    let operation = CancellationToken::new();
    let join = client
        .telepathy
        .join_room_with_operation(vec![member.to_string()], &operation);
    let cancel = async {
        tokio::time::timeout(Duration::from_secs(10), waiting.wait_entered())
            .await
            .expect("room controller must reach Waiting");
        client
            .session_status_probe
            .wait_for(member.as_bytes(), SessionStatus::Connecting)
            .await;
        let generation = client.telepathy.current_room_generation().await.unwrap();
        operation.cancel();
        wait_for_slot_idle(&client, &member.to_string()).await;
        generation
    };
    let (joined, cancelled_generation) = tokio::join!(join, cancel);
    joined.expect("cancelled room join should resolve cleanly");
    waiting.release();
    client.session_status_probe.release_connecting();

    assert_eq!(client.telepathy.current_room_generation().await, None);
    assert_call_slot_idle(
        &client,
        "cancelling the published room must release the slot",
    );

    // Neither the released Waiting callback nor the obsolete member dial
    // should deliver a late promotion after the controller has torn down.
    sleep(Duration::from_millis(500)).await;
    let states = call_state_snapshot(&call_states);
    assert!(
        !states
            .iter()
            .any(|state| matches!(state, CallState::Waiting | CallState::Connected)),
        "cancelled room must never deliver Waiting or Connected; states={states:?}"
    );

    client
        .telepathy
        .join_room(vec![])
        .await
        .expect("slot should accept a new room");
    let retry_generation = client.telepathy.current_room_generation().await.unwrap();
    assert_ne!(retry_generation, cancelled_generation);
    client.telepathy.end_call().await;
    wait_for_slot_idle(&client, &member.to_string()).await;
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_room_interrupts_gated_peer_output_setup() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("room-output-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("room-output-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let peer_a = contact_a.get_peer_id().to_string();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let room_members = sorted_room_members(&contact_a, &contact_b);

    let device_probe = DeviceSelectionProbe::default();
    let output_gate = OutputOpenGate::default();
    let host_a = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
        .with_device_selection_probe(device_probe.clone())
        .with_output_open_gate(output_gate.clone());

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        host_a,
        call_states_a.clone(),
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
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .set_output_device(Some(MOCK_DEVICE_ID.to_string()))
        .await;

    let operation_a = CancellationToken::new();
    // B's `RoomJoin(a)` does not show that A is parked. B emits it after its own
    // admission, so cancelling on it can end A's room before A opens an output. The
    // waiter needs a blocking thread, see `OutputOpenGate::wait_until_entered`.
    let cancel_after_open_output = {
        let operation = operation_a.clone();
        let output_gate = output_gate.clone();
        tokio::task::spawn_blocking(move || {
            output_gate.wait_until_entered();
            operation.cancel();
            output_gate.release();
        })
    };

    client_a
        .telepathy
        .join_room_with_operation(room_members.clone(), &operation_a)
        .await
        .expect("client a should join room");
    client_b
        .telepathy
        .join_room(room_members)
        .await
        .expect("client b should join room");

    cancel_after_open_output
        .await
        .expect("output gate cancellation task should finish");
    // The gated open was A's per-peer output on the selected device.
    device_probe
        .wait_for(DeviceSelectionOperation::OpenOutput, MOCK_DEVICE_ID, 1)
        .await;

    wait_for_slot_idle(&client_a, &peer_a).await;
    assert!(
        client_a.telepathy.current_room_generation().await.is_none(),
        "A's room_state must be cleared after cancelling gated peer output setup"
    );

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// The room cannot act while the driver opens a speaker for a member. A microphone that
/// fails meanwhile ends the room afterwards. See `room-2-1` in
/// docs/findings/2026-12-18-network-race-audit/room-2.md.
#[tokio::test(flavor = "multi_thread")]
async fn a_microphone_that_fails_while_a_speaker_opens_still_ends_the_room() {
    init_test_tracing();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let (key_a, key_b) = (SecretKey::generate(), SecretKey::generate());
    let contact = |name: &str, key: &SecretKey| {
        Contact::new(name.to_string(), key.public().to_string()).unwrap()
    };
    let (contact_a, contact_b) = (contact("Amara Okafor", &key_a), contact("Björn", &key_b));
    let members = sorted_room_members(&contact_a, &contact_b);
    let microphone = StreamErrorProbe::new();
    let speaker = OutputOpenGate::default();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let client_a = build_client(
        shared_relay_map(),
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        CallbackCapturingAudioHost::new(microphone.clone(), StreamErrorProbe::new())
            .with_output_open_gate(speaker.clone()),
        call_states.clone(),
    )
    .await;
    let client_b = build_client(
        shared_relay_map(),
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::default(),
    )
    .await;
    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    client_a.telepathy.join_room(members.clone()).await.unwrap();
    client_b.telepathy.join_room(members).await.unwrap();
    let opening = speaker.clone();
    tokio::task::spawn_blocking(move || opening.wait_until_entered())
        .await
        .unwrap();

    microphone.trigger(simulated_stream_error("microphone unplugged"));
    speaker.release();

    wait_for_call_ended_contains(&call_states, "Microphone", false, "the room").await;
    wait_for_slot_idle(&client_a, &contact_a.get_peer_id().to_string()).await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_input_task_panic_clears_ownership_and_notifies_once() {
    init_test_tracing();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let host = CallbackCapturingAudioHost::new(
        crate::common::StreamErrorProbe::new(),
        crate::common::StreamErrorProbe::new(),
    );
    let client = build_client(
        shared_relay_map(),
        SecretKey::generate(),
        vec![],
        &CodecConfig::new(true, true, 5.0),
        host.clone(),
        call_states.clone(),
    )
    .await;

    client
        .telepathy
        .join_room(vec![])
        .await
        .expect("room should start before its input task panics");
    host.panic_input.store(true, Relaxed);

    wait_for_call_ended_contains(
        &call_states,
        "Microphone error",
        false,
        "room input task panic",
    )
    .await;
    wait_for_slot_idle(&client, "room input task panic should release its slot").await;
    assert!(client.telepathy.current_room_generation().await.is_none());
    assert_call_slot_idle(&client, "room input task panic should leave slot idle");
    assert_eq!(
        call_state_snapshot(&call_states)
            .iter()
            .filter(|state| matches!(state, CallState::CallEnded(_, _)))
            .count(),
        1,
        "room input task panic must emit exactly one terminal callback"
    );

    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_peer_disconnect_emits_room_leave_once() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("room-client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("room-client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let peer_b = contact_b.get_peer_id().to_string();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let room_members = sorted_room_members(&contact_a, &contact_b);

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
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
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;

    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client a should join room");
    client_b
        .telepathy
        .join_room(room_members)
        .await
        .expect("client b should join room");

    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;

    client_b.is_active.store(false, Relaxed);
    client_b.telepathy.stop_session(&contact_a).await;

    wait_for_room_leave_count(&call_states_a, &peer_b, 1).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_b, 1, Duration::from_secs(1)).await;

    let states_a = call_state_snapshot(&call_states_a);
    assert_eq!(
        room_leave_count(&states_a, &peer_b),
        1,
        "peer b should leave exactly once after a disconnect"
    );
    assert_room_event_sequence(
        &states_a,
        &peer_b,
        [RoomEventKind::Join, RoomEventKind::Leave],
    );

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_peer_disconnect_then_rejoin_emits_leave_then_join() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("room-client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("room-client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let peer_b = contact_b.get_peer_id().to_string();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let room_members = sorted_room_members(&contact_a, &contact_b);

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
    )
    .await;

    let client_b = build_client_with(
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
        Arc::new(Mutex::new(Vec::new())),
        CallbackSpec::default(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;

    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client a should join room");
    client_b
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client b should join room");

    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;

    client_b.is_active.store(false, Relaxed);
    client_b.remove_contact(&contact_a).await;
    wait_for_room_leave_count(&call_states_a, &peer_b, 1).await;
    client_b.telepathy.start_session(&contact_a).await;

    wait_for_sessions(&client_b, &contact_a, &client_a, &contact_b).await;
    wait_for_room_join_count(&call_states_a, &peer_b, 2).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_b, 1, Duration::from_secs(1)).await;

    let states_a = call_state_snapshot(&call_states_a);
    assert_eq!(
        room_leave_count(&states_a, &peer_b),
        1,
        "peer b should emit one room leave before rejoining"
    );
    assert_room_event_sequence(
        &states_a,
        &peer_b,
        [
            RoomEventKind::Join,
            RoomEventKind::Leave,
            RoomEventKind::Join,
        ],
    );

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_multiple_quick_reconnects_do_not_emit_stale_room_leave() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("room-client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("room-client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let peer_b = contact_b.get_peer_id().to_string();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let room_members = sorted_room_members(&contact_a, &contact_b);

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
    )
    .await;

    let client_b = build_client_with(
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
        Arc::new(Mutex::new(Vec::new())),
        CallbackSpec::default(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;

    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client a should join room");
    client_b
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client b should join room");

    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;

    client_b.is_active.store(false, Relaxed);
    client_b.remove_contact(&contact_a).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_b, &contact_a, &client_a, &contact_b).await;
    wait_for_room_join_count(&call_states_a, &peer_b, 2).await;

    client_b.is_active.store(false, Relaxed);
    client_b.remove_contact(&contact_a).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_b, &contact_a, &client_a, &contact_b).await;
    wait_for_room_join_count(&call_states_a, &peer_b, 3).await;

    wait_for_no_extra_room_leave(&call_states_a, &peer_b, 2, Duration::from_secs(2)).await;

    let states_a = call_state_snapshot(&call_states_a);
    assert_eq!(
        room_leave_count(&states_a, &peer_b),
        2,
        "quick reconnects should emit one room leave per real disconnect"
    );
    assert_room_event_sequence(
        &states_a,
        &peer_b,
        [
            RoomEventKind::Join,
            RoomEventKind::Leave,
            RoomEventKind::Join,
            RoomEventKind::Leave,
            RoomEventKind::Join,
        ],
    );

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_client_room_join_connects_and_reports_join() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("room-client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("room-client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id().to_string();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let room_members = sorted_room_members(&contact_a, &contact_b);

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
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
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client a should join room");
    client_b
        .telepathy
        .join_room(room_members)
        .await
        .expect("client b should join room");

    wait_for_slot_room_call(&client_a, "client_a_pre_join").await;
    wait_for_slot_room_call(&client_b, "client_b_pre_join").await;

    let generation_a = client_a
        .telepathy
        .current_room_generation()
        .await
        .expect("client_a should have an installed RoomState after wait_for_slot_room_call");
    let generation_b = client_b
        .telepathy
        .current_room_generation()
        .await
        .expect("client_b should have an installed RoomState after wait_for_slot_room_call");
    assert!(
        generation_a > 0,
        "client_a room generation should be a positive value after join_room; got {generation_a}"
    );
    assert!(
        generation_b > 0,
        "client_b room generation should be a positive value after join_room; got {generation_b}"
    );

    wait_for_connected(&call_states_a, "alice").await;
    wait_for_connected(&call_states_b, "bob").await;
    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 1).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_b, 0, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_a, 0, Duration::from_secs(1)).await;

    let states_a = call_state_snapshot(&call_states_a);
    let states_b = call_state_snapshot(&call_states_b);
    assert_eq!(
        room_join_count(&states_a, &peer_b),
        1,
        "client a should observe exactly one RoomJoin for client b; got states={states_a:?}"
    );
    assert_eq!(
        room_join_count(&states_b, &peer_a),
        1,
        "client b should observe exactly one RoomJoin for client a; got states={states_b:?}"
    );
    assert_eq!(
        room_leave_count(&states_a, &peer_b),
        0,
        "client a should not observe a RoomLeave while the room is stable; got states={states_a:?}"
    );
    assert_eq!(
        room_leave_count(&states_b, &peer_a),
        0,
        "client b should not observe a RoomLeave while the room is stable; got states={states_b:?}"
    );
    assert_room_event_sequence(&states_a, &peer_b, [RoomEventKind::Join]);
    assert_room_event_sequence(&states_b, &peer_a, [RoomEventKind::Join]);

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_end_releases_slot_and_allows_rejoin() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("room-client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("room-client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id().to_string();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let room_members = sorted_room_members(&contact_a, &contact_b);

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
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

    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client a should join room (first)");
    client_b
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client b should join room (first)");
    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 1).await;
    let first_generation_a = client_a
        .telepathy
        .current_room_generation()
        .await
        .expect("client_a should have RoomState after first join");
    let first_generation_b = client_b
        .telepathy
        .current_room_generation()
        .await
        .expect("client_b should have RoomState after first join");

    // A bare start permit names no pending outgoing call, so the idle loop must discard
    // it.
    let a_session_for_b = client_a
        .telepathy
        .session(&contact_b.get_peer_id())
        .await
        .expect("client_a should have a session for contact_b while in the room");
    a_session_for_b.start_call.notify_one();
    let b_session_for_a = client_b
        .telepathy
        .session(&contact_a.get_peer_id())
        .await
        .expect("client_b should have a session for contact_a while in the room");
    b_session_for_a.start_call.notify_one();

    client_a.telepathy.end_call().await;
    // Otherwise B's own end_call races A's goodbye, and B reports A's departure only when
    // the goodbye wins.
    wait_for_room_leave_count(&call_states_b, &peer_a, 1).await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a).await;
    wait_for_slot_idle(&client_b, &peer_b).await;
    let after_end_a = client_a.telepathy.current_room_generation().await.is_none();
    let after_end_b = client_b.telepathy.current_room_generation().await.is_none();
    assert!(
        after_end_a,
        "client_a room_state should be cleared after end_call; a stale controller would still be holding the entry"
    );
    assert!(
        after_end_b,
        "client_b room_state should be cleared after end_call; a stale controller would still be holding the entry"
    );

    assert_slot_remains_outside_direct_call_states(
        &client_a,
        &contact_b.get_peer_id(),
        "client_a",
        Duration::from_secs(2),
    )
    .await;
    assert_slot_remains_outside_direct_call_states(
        &client_b,
        &contact_a.get_peer_id(),
        "client_b",
        Duration::from_secs(2),
    )
    .await;

    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client a should re-join room");
    client_b
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client b should re-join room");
    wait_for_room_join_count(&call_states_a, &peer_b, 2).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 2).await;
    let second_generation_a = client_a
        .telepathy
        .current_room_generation()
        .await
        .expect("client_a should have RoomState after re-join");
    let second_generation_b = client_b
        .telepathy
        .current_room_generation()
        .await
        .expect("client_b should have RoomState after re-join");
    assert!(
        second_generation_a > first_generation_a,
        "re-join should bump the room generation; first={first_generation_a}, second={second_generation_a}"
    );
    assert!(
        second_generation_b > first_generation_b,
        "re-join should bump the room generation; first={first_generation_b}, second={second_generation_b}"
    );

    // B's single Leave is A's departure observed above.
    wait_for_no_extra_room_leave(&call_states_a, &peer_b, 0, Duration::from_secs(3)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_a, 1, Duration::from_secs(3)).await;

    let states_a = call_state_snapshot(&call_states_a);
    let states_b = call_state_snapshot(&call_states_b);
    assert_eq!(
        room_leave_count(&states_a, &peer_b),
        0,
        "client a should not observe a RoomLeave for client b across the end_call -> join_room cycle; got states={states_a:?}"
    );
    // A's own hang-up is a local slot transition and emits no `RoomLeave`.
    assert_room_event_sequence(
        &states_a,
        &peer_b,
        [RoomEventKind::Join, RoomEventKind::Join],
    );
    assert_room_event_sequence(
        &states_b,
        &peer_a,
        [
            RoomEventKind::Join,
            RoomEventKind::Leave,
            RoomEventKind::Join,
        ],
    );

    shutdown_guard.disarm();
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_room_end_immediately_rejoins_without_direct_negotiation() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let key_c = SecretKey::generate();
    let contact_a = Contact::new("rejoin-race-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("rejoin-race-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let contact_c = Contact::new("rejoin-race-c".to_string(), key_c.public().to_string())
        .expect("contact c invalid");
    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id().to_string();
    let peer_c = contact_c.get_peer_id().to_string();
    let mut room_members = vec![peer_a.clone(), peer_b.clone(), peer_c.clone()];
    room_members.sort();

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let call_states_c = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_a = PendingAcceptProbe::default();
    let accept_probe_b = PendingAcceptProbe::default();
    let accept_probe_c = PendingAcceptProbe::default();
    let client_a = build_client_with_accept_probe(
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
        accept_probe_a.clone(),
    )
    .await;
    let client_b = build_client_with_accept_probe(
        relay_map,
        key_b,
        vec![contact_a.clone(), contact_c.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_b.clone(),
        accept_probe_b.clone(),
    )
    .await;
    let client_c = build_client_with_accept_probe(
        relay_map,
        key_c,
        vec![contact_a.clone(), contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_c.clone(),
        accept_probe_c.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_a.telepathy.start_session(&contact_c).await;
    client_b.telepathy.start_session(&contact_a).await;
    client_b.telepathy.start_session(&contact_c).await;
    client_c.telepathy.start_session(&contact_a).await;
    client_c.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    wait_for_sessions(&client_a, &contact_c, &client_c, &contact_a).await;
    wait_for_sessions(&client_b, &contact_c, &client_c, &contact_b).await;

    let (join_a, join_b, join_c) = tokio::join!(
        client_a.telepathy.join_room(room_members.clone()),
        client_b.telepathy.join_room(room_members.clone()),
        client_c.telepathy.join_room(room_members.clone()),
    );
    join_a.expect("client a should establish the initial room mesh");
    join_b.expect("client b should establish the initial room mesh");
    join_c.expect("client c should establish the initial room mesh");
    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;
    wait_for_room_join_count(&call_states_a, &peer_c, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_c, 1).await;
    wait_for_room_join_count(&call_states_c, &peer_a, 1).await;
    wait_for_room_join_count(&call_states_c, &peer_b, 1).await;

    // Rejoin as soon as every slot is released. A stale reconcile that latched a direct
    // start permit would make one of the joins fail with CallAlreadyActive.
    tokio::join!(
        client_a.telepathy.end_call(),
        client_b.telepathy.end_call(),
        client_c.telepathy.end_call(),
    );
    let (rejoin_a, rejoin_b, rejoin_c) = tokio::join!(
        client_a.telepathy.join_room(room_members.clone()),
        client_b.telepathy.join_room(room_members.clone()),
        client_c.telepathy.join_room(room_members),
    );
    rejoin_a.expect("client a should immediately rejoin after concurrent room teardown");
    rejoin_b.expect("client b should immediately rejoin after concurrent room teardown");
    rejoin_c.expect("client c should immediately rejoin after concurrent room teardown");

    wait_for_room_join_count(&call_states_a, &peer_b, 2).await;
    wait_for_room_join_count(&call_states_a, &peer_c, 2).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 2).await;
    wait_for_room_join_count(&call_states_b, &peer_c, 2).await;
    wait_for_room_join_count(&call_states_c, &peer_a, 2).await;
    wait_for_room_join_count(&call_states_c, &peer_b, 2).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    wait_for_sessions(&client_a, &contact_c, &client_c, &contact_a).await;
    wait_for_sessions(&client_b, &contact_c, &client_c, &contact_b).await;
    wait_for_slot_room_call(&client_a, "client a after immediate room rejoin").await;
    wait_for_slot_room_call(&client_b, "client b after immediate room rejoin").await;
    wait_for_slot_room_call(&client_c, "client c after immediate room rejoin").await;

    assert_eq!(
        accept_probe_a.opened.load(Relaxed),
        0,
        "client a must not receive a ghost direct-call prompt"
    );
    assert_eq!(
        accept_probe_b.opened.load(Relaxed),
        0,
        "client b must not receive a ghost direct-call prompt"
    );
    assert_eq!(
        accept_probe_c.opened.load(Relaxed),
        0,
        "client c must not receive a ghost direct-call prompt"
    );

    let states_a = call_state_snapshot(&call_states_a);
    let states_b = call_state_snapshot(&call_states_b);
    let states_c = call_state_snapshot(&call_states_c);
    for (label, states) in [
        ("client a", &states_a),
        ("client b", &states_b),
        ("client c", &states_c),
    ] {
        assert!(
            !states
                .iter()
                .any(|state| matches!(state, CallState::CallEnded(_, _))),
            "{label} must not observe a direct-call timeout or terminal state; states={states:?}"
        );
    }
    assert_room_rejoin_sequence(&states_a, &peer_b);
    assert_room_rejoin_sequence(&states_a, &peer_c);
    assert_room_rejoin_sequence(&states_b, &peer_a);
    assert_room_rejoin_sequence(&states_b, &peer_c);
    assert_room_rejoin_sequence(&states_c, &peer_a);
    assert_room_rejoin_sequence(&states_c, &peer_b);

    tokio::join!(
        client_a.telepathy.end_call(),
        client_b.telepathy.end_call(),
        client_c.telepathy.end_call(),
    );
    wait_for_slot_idle(&client_a, &peer_a).await;
    wait_for_slot_idle(&client_b, &peer_b).await;
    wait_for_slot_idle(&client_c, &peer_c).await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
    client_c.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_peer_rejection_does_not_end_active_room() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let key_c = SecretKey::generate();
    let contact_a = Contact::new("room-client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("room-client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let contact_c = Contact::new("room-client-c".to_string(), key_c.public().to_string())
        .expect("contact c invalid");

    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id().to_string();
    let peer_c = contact_c.get_peer_id().to_string();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let call_states_c = Arc::new(Mutex::new(Vec::new()));
    let mut room_members = vec![peer_a.clone(), peer_b.clone(), peer_c];
    room_members.sort();

    let client_a = build_client(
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
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone(), contact_c.clone()],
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
    let client_c = build_client(
        relay_map,
        key_c,
        vec![contact_a.clone(), contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_c,
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_a.telepathy.start_session(&contact_c).await;
    client_b.telepathy.start_session(&contact_a).await;
    client_b.telepathy.start_session(&contact_c).await;
    client_c.telepathy.start_session(&contact_a).await;
    client_c.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    wait_for_sessions(&client_a, &contact_c, &client_c, &contact_a).await;
    wait_for_sessions(&client_b, &contact_c, &client_c, &contact_b).await;

    // C has live sessions but never enters the room. It rejects A and B's room
    // Hello messages while their matching room negotiations complete.
    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client a should join room");
    client_b
        .telepathy
        .join_room(room_members)
        .await
        .expect("client b should join room");
    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 1).await;
    wait_for_slot_room_call(&client_a, "client a after peer rejection").await;
    wait_for_slot_room_call(&client_b, "client b after peer rejection").await;

    // A rejected negotiation must not wait for its HelloAck timeout and then end the
    // room.
    sleep(Duration::from_secs(11)).await;
    wait_for_slot_room_call(&client_a, "client a after rejection timeout window").await;
    wait_for_slot_room_call(&client_b, "client b after rejection timeout window").await;
    let states_a = call_state_snapshot(&call_states_a);
    let states_b = call_state_snapshot(&call_states_b);
    assert!(
        !states_a
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(_, _))),
        "client a emitted global CallEnded after C rejected its room negotiation; states={states_a:?}"
    );
    assert!(
        !states_b
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(_, _))),
        "client b emitted global CallEnded after C rejected its room negotiation; states={states_b:?}"
    );

    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a).await;
    wait_for_slot_idle(&client_b, &peer_b).await;

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
    client_c.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_peer_leave_and_rejoin_reestablishes_mesh() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let key_c = SecretKey::generate();
    let contact_a = Contact::new("room-client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("room-client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let contact_c = Contact::new("room-client-c".to_string(), key_c.public().to_string())
        .expect("contact c invalid");

    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id().to_string();
    let peer_c = contact_c.get_peer_id().to_string();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let call_states_c = Arc::new(Mutex::new(Vec::new()));

    let mut room_members = vec![peer_a.clone(), peer_b.clone(), peer_c.clone()];
    room_members.sort();

    let client_a = build_client(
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
    )
    .await;

    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone(), contact_c.clone()],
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

    let client_c = build_client_with(
        relay_map,
        key_c,
        vec![contact_a.clone(), contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_c.clone(),
        CallbackSpec::default(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_a.telepathy.start_session(&contact_c).await;
    client_b.telepathy.start_session(&contact_a).await;
    client_b.telepathy.start_session(&contact_c).await;
    client_c.telepathy.start_session(&contact_a).await;
    client_c.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    wait_for_sessions(&client_a, &contact_c, &client_c, &contact_a).await;
    wait_for_sessions(&client_b, &contact_c, &client_c, &contact_b).await;

    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client a should join room");
    client_b
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client b should join room");
    client_c
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client c should join room");

    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;
    wait_for_room_join_count(&call_states_a, &peer_c, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_c, 1).await;
    wait_for_room_join_count(&call_states_c, &peer_a, 1).await;
    wait_for_room_join_count(&call_states_c, &peer_b, 1).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_b, 0, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_c, 0, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_a, 0, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_c, 0, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_c, &peer_a, 0, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_c, &peer_b, 0, Duration::from_secs(1)).await;

    client_c.telepathy.end_call().await;
    wait_for_slot_idle(&client_c, &peer_c).await;
    wait_for_room_leave_count(&call_states_a, &peer_c, 1).await;
    wait_for_room_leave_count(&call_states_b, &peer_c, 1).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_c, 1, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_c, 1, Duration::from_secs(1)).await;

    let after_leave_a = call_state_snapshot(&call_states_a);
    let after_leave_b = call_state_snapshot(&call_states_b);
    assert_eq!(
        room_leave_count(&after_leave_a, &peer_c),
        1,
        "client a should observe exactly one RoomLeave(C) after C's end_call; got states={after_leave_a:?}"
    );
    assert_eq!(
        room_leave_count(&after_leave_b, &peer_c),
        1,
        "client b should observe exactly one RoomLeave(C) after C's end_call; got states={after_leave_b:?}"
    );

    // Removing A retires C's session with A, so the new `Join` arrives on a
    // new connection, with a different `connection_id` from the old `Leave`.
    client_c.is_active.store(false, Relaxed);
    client_c.remove_contact(&contact_a).await;
    client_c.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_c, &contact_a, &client_a, &contact_c).await;
    wait_for_sessions(&client_c, &contact_b, &client_b, &contact_c).await;
    client_c
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client c should re-join room");
    wait_for_room_join_count(&call_states_a, &peer_c, 2).await;
    wait_for_room_join_count(&call_states_b, &peer_c, 2).await;
    // 3-second window catches a stale `Leave` from the previous transport that
    // races the new `Join` handler.
    wait_for_no_extra_room_leave(&call_states_a, &peer_c, 1, Duration::from_secs(3)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_c, 1, Duration::from_secs(3)).await;

    let states_a = call_state_snapshot(&call_states_a);
    let states_b = call_state_snapshot(&call_states_b);
    assert_eq!(
        room_leave_count(&states_a, &peer_c),
        1,
        "client a should observe exactly one RoomLeave(C) across leave+rejoin; got states={states_a:?}"
    );
    assert_eq!(
        room_leave_count(&states_b, &peer_c),
        1,
        "client b should observe exactly one RoomLeave(C) across leave+rejoin; got states={states_b:?}"
    );
    assert_room_event_sequence(
        &states_a,
        &peer_c,
        [
            RoomEventKind::Join,
            RoomEventKind::Leave,
            RoomEventKind::Join,
        ],
    );
    assert_room_event_sequence(
        &states_b,
        &peer_c,
        [
            RoomEventKind::Join,
            RoomEventKind::Leave,
            RoomEventKind::Join,
        ],
    );

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
    client_c.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_duplicate_join_is_busy_then_idempotent() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("room-client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("room-client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let peer_a = contact_a.get_peer_id().to_string();
    let room_members = sorted_room_members(&contact_a, &contact_b);

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Default::default(),
    )
    .await;

    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("first join_room should succeed");
    wait_for_slot_room_call(&client_a, "after first join").await;

    let second = client_a.telepathy.join_room(room_members.clone()).await;
    assert!(
        second.is_err(),
        "second join_room while the slot is RoomCall must return Err; got {second:?}"
    );

    client_a.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a).await;

    let first_generation = 1u64;
    client_a
        .telepathy
        .join_room(room_members)
        .await
        .expect("post-end_call join_room should succeed");
    wait_for_slot_room_call(&client_a, "after post-end_call join").await;
    let second_generation = client_a
        .telepathy
        .current_room_generation()
        .await
        .expect("client_a should have RoomState after post-end_call join");
    assert!(
        second_generation > first_generation,
        "post-end_call join_room should bump the room generation; first={first_generation}, second={second_generation}"
    );

    client_a.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_end_call_during_parked_waiting_callback_tears_down() {
    init_test_tracing();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let waiting_gate = Gate::default();

    let client = build_client_with(
        shared_relay_map(),
        SecretKey::generate(),
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states.clone(),
        CallbackSpec {
            waiting_gate: Some(waiting_gate.clone()),
            ..Default::default()
        },
    )
    .await;

    client
        .telepathy
        .join_room(vec![])
        .await
        .expect("join_room should publish RoomState and return");

    waiting_gate.wait_entered().await;

    let generation = client
        .telepathy
        .current_room_generation()
        .await
        .expect("RoomState should be installed while Waiting is parked");
    assert!(
        generation > 0,
        "Waiting must be parked against a real RoomState generation; got {generation}"
    );
    wait_for_slot_room_call(&client, "slot held while Waiting parked").await;

    tokio::time::timeout(Duration::from_secs(15), client.telepathy.end_call())
        .await
        .expect("end_call must return when Waiting is parked; a stale controller would block wait_for_release forever");

    assert!(
        client.telepathy.current_room_generation().await.is_none(),
        "room_state must be cleared after end_call tore down the parked controller"
    );

    assert_call_slot_idle(
        &client,
        "end_call during parked Waiting must release the call slot",
    );

    let states = call_state_snapshot(&call_states);
    assert!(
        !states
            .iter()
            .any(|state| matches!(state, CallState::Waiting)),
        "Waiting must not be delivered after teardown won the race; states={states:?}"
    );

    waiting_gate.release();

    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn parked_call_ended_callback_does_not_wedge_room_slot_ownership() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new(
        "wedge-room-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "wedge-room-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");

    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id().to_string();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let room_members = sorted_room_members(&contact_a, &contact_b);
    let call_ended_gate_a = Gate::default();

    let host_a = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new());

    let client_a = build_client_with(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        host_a.clone(),
        call_states_a.clone(),
        CallbackSpec {
            call_ended_gate: Some(call_ended_gate_a.clone()),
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

    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client a should join room");
    client_b
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client b should join room");
    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 1).await;
    let first_generation_a = client_a
        .telepathy
        .current_room_generation()
        .await
        .expect("client_a should have RoomState after first join");

    let slot_in_room = client_a.telepathy.call_slot().snapshot();
    assert_eq!(
        slot_in_room.state,
        telepathy_core::internal::call::slot::CallSlotState::RoomCall,
        "slot should be RoomCall while the room is up; got {slot_in_room:?}"
    );

    // The panicked input task ends the room. The slot must be released before `CallEnded`
    // is delivered, so that a parked callback cannot hold it.
    host_a.panic_input.store(true, Relaxed);

    tokio::time::timeout(Duration::from_secs(15), call_ended_gate_a.wait_entered())
        .await
        .expect("client_a must observe CallEnded from its input task panic");

    let room_generation_after_panic = tokio::time::timeout(
        Duration::from_secs(15),
        client_a.telepathy.current_room_generation(),
    )
    .await
    .expect("current_room_generation must resolve within 15s");
    assert!(
        room_generation_after_panic.is_none(),
        "client_a room_state must be cleared after the controller tore down; \
         a regression would leave it installed and wedge a fresh join"
    );
    wait_for_slot_idle(&client_a, &peer_a).await;
    assert_call_slot_idle(
        &client_a,
        "client_a slot must be Idle while the CallEnded callback is parked; \
         a regression would leave it RoomCall",
    );

    // B must first leave its still-active room so that the mesh re-establishes cleanly.
    call_ended_gate_a.release();
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_b, &peer_b).await;
    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client_a should re-join room after the previous slot was released");
    client_b
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client_b should re-join room");
    wait_for_room_join_count(&call_states_a, &peer_b, 2).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 2).await;
    let second_generation_a = client_a
        .telepathy
        .current_room_generation()
        .await
        .expect("client_a should have RoomState after re-join");
    assert!(
        second_generation_a > first_generation_a,
        "re-join should bump the room generation; first={first_generation_a}, second={second_generation_a}"
    );

    shutdown_guard.disarm();
    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a).await;
    wait_for_slot_idle(&client_b, &peer_b).await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cold_room_join_admits_member_before_room_state_publication() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() < key_b.public() {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new("cold-room-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("cold-room-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_a_str = peer_a.to_string();
    let peer_b_str = peer_b.to_string();
    let room_members = sorted_room_members(&contact_a, &contact_b);

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));

    // The gate holds B's join before it publishes its `RoomState`.
    let device_probe_b = DeviceSelectionProbe::default();
    let input_gate_b = InputSampleRateGate::default();
    let host_b = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
        .with_device_selection_probe(device_probe_b.clone())
        .with_input_sample_rate_gate(input_gate_b.clone());

    // Neither is a contact of the other, so A's dial takes the room-admission path.
    let client_a = build_client(
        relay_map,
        key_a,
        vec![],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![],
        &codec_config,
        host_b,
        call_states_b.clone(),
    )
    .await;

    // B's input device must resolve to MOCK_DEVICE_ID so the device-selection
    // probe records the matching id when `input_sample_rate` is reached.
    client_b
        .telepathy
        .set_input_device(Some(MOCK_DEVICE_ID.to_string()))
        .await;

    let client_b = Arc::new(client_b);

    // The gate blocks the polling thread, so B's join needs a task of its own.
    let b_join_handle = {
        let members = room_members.clone();
        let client_b = Arc::clone(&client_b);
        tokio::spawn(async move { client_b.telepathy.join_room(members).await })
    };

    // Deterministically confirm B is parked inside `plan_room_capture` before A
    // joins: the probe records InputSampleRate before the gate blocks.
    device_probe_b
        .wait_for(DeviceSelectionOperation::InputSampleRate, MOCK_DEVICE_ID, 1)
        .await;

    client_a
        .telepathy
        .join_room(room_members)
        .await
        .expect("client a should join room");

    let admitted = async {
        while client_b.telepathy.session_id(&peer_a).await.is_none() {
            sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), admitted)
        .await
        .expect("B admits a room member that is not a contact");
    assert!(
        client_b.telepathy.current_room_generation().await.is_none(),
        "B must admit A before publishing RoomState"
    );

    // Await B's join before asserting, so that a failed assertion cannot strand the
    // blocked task.
    input_gate_b.release();
    let b_join_result = b_join_handle
        .await
        .expect("b join task should complete after gate release");
    b_join_result.expect("client b should join room after gate release");

    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    wait_for_slot_room_call(&client_a, "client_a after cold room join").await;
    wait_for_slot_room_call(&client_b, "client_b after cold room join").await;
    wait_for_room_join_count(&call_states_a, &peer_b_str, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a_str, 1).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_b_str, 0, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_a_str, 0, Duration::from_secs(1)).await;

    let states_a = call_state_snapshot(&call_states_a);
    let states_b = call_state_snapshot(&call_states_b);
    assert_room_event_sequence(&states_a, &peer_b_str, [RoomEventKind::Join]);
    assert_room_event_sequence(&states_b, &peer_a_str, [RoomEventKind::Join]);

    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;

    shutdown_guard.disarm();
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_session_collision_handoff_keeps_membership_until_replacement_is_admitted() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    // An incoming replacement wins only when the local peer sorts last.
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() > key_b.public() {
            break (key_a, key_b);
        }
    };
    let cancelled_replacement_key = key_b.clone();
    let admitted_replacement_key = key_b.clone();
    let contact_a = Contact::new(
        "handoff-room-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "handoff-room-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_a_str = peer_a.to_string();
    let peer_b_str = peer_b.to_string();
    let room_members = sorted_room_members(&contact_a, &contact_b);

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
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
        call_states_b,
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client a should join room");
    client_b
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client b should join room");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 1).await;

    let old_session_id = client_a
        .telepathy
        .session_id(&peer_b)
        .await
        .expect("client a should have the admitted room session");

    // This replacement wins the collision but never negotiates the room. When it shuts
    // down, the admitted session must be restored.
    let cancelled_replacement = build_client(
        relay_map,
        cancelled_replacement_key,
        vec![contact_a.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    cancelled_replacement
        .telepathy
        .start_session(&contact_a)
        .await;

    wait_for_stable_session_pair(
        &client_a,
        &peer_b,
        &cancelled_replacement,
        &peer_a,
        Some(old_session_id),
    )
    .await;
    assert_eq!(
        room_leave_count(&call_state_snapshot(&call_states_a), &peer_b_str),
        0,
        "the old room connection must remain effective while the replacement is unadmitted"
    );
    cancelled_replacement.telepathy.shutdown().await;

    wait_for_stable_session_pair(&client_a, &peer_b, &client_b, &peer_a, None).await;
    assert_eq!(
        client_a.telepathy.session_id(&peer_b).await,
        Some(old_session_id),
        "a cancelled replacement must restore the admitted old room session"
    );
    wait_for_no_extra_room_leave(&call_states_a, &peer_b_str, 0, Duration::from_secs(1)).await;

    // The old transport stays in use until this replacement is admitted, so there is a
    // second Join and no Leave.
    let admitted_replacement = build_client(
        relay_map,
        admitted_replacement_key,
        vec![],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    admitted_replacement
        .telepathy
        .join_room(room_members)
        .await
        .expect("replacement should join room");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 2).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_b_str, 0, Duration::from_secs(1)).await;
    assert_room_event_sequence(
        &call_state_snapshot(&call_states_a),
        &peer_b_str,
        [RoomEventKind::Join, RoomEventKind::Join],
    );

    admitted_replacement.telepathy.end_call().await;
    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    wait_for_slot_idle(&admitted_replacement, &peer_b_str).await;
    admitted_replacement.telepathy.shutdown().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn active_room_retains_same_identity_candidate_until_predecessor_finishes() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() < key_b.public() {
            break (key_a, key_b);
        }
    };
    let replacement_key_b = key_b.clone();
    let contact_a = Contact::new(
        "stale-room-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "stale-room-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_a_str = peer_a.to_string();
    let peer_b_str = peer_b.to_string();
    let room_members = sorted_room_members(&contact_a, &contact_b);
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_old_b = Arc::new(Mutex::new(Vec::new()));
    let call_states_replacement_b = Arc::new(Mutex::new(Vec::new()));

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
    )
    .await;
    let old_client_b = build_client(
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
        call_states_old_b,
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    old_client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &old_client_b, &contact_a).await;
    let (join_a, join_b) = tokio::join!(
        client_a.telepathy.join_room(room_members.clone()),
        old_client_b.telepathy.join_room(room_members.clone()),
    );
    join_a.expect("client_a should join the room");
    join_b.expect("old client_b should join the room");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 1).await;

    let predecessor_id = client_a
        .telepathy
        .session_id(&peer_b)
        .await
        .expect("client_a should register the admitted predecessor");

    let replacement_client_b = build_client(
        relay_map,
        replacement_key_b,
        vec![contact_a.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_replacement_b,
    )
    .await;
    replacement_client_b
        .telepathy
        .start_session(&contact_a)
        .await;
    replacement_client_b
        .session_status_probe
        .wait_for(
            peer_a.as_bytes(),
            SessionStatus::Connected {
                relayed: false,
                remote_address: String::new(),
            },
        )
        .await;

    assert_eq!(
        client_a.telepathy.session_id(&peer_b).await,
        Some(predecessor_id),
        "the active-room candidate must wait while the admitted predecessor remains live"
    );

    old_client_b.telepathy.shutdown().await;

    // The Connected status can come long before the deferred candidate is promoted, so
    // poll the session itself.
    let promoted = async {
        loop {
            let current = client_a.telepathy.session_id(&peer_b).await;
            if current != Some(predecessor_id) {
                return;
            }
            sleep(Duration::from_millis(25)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(60), promoted)
        .await
        .unwrap_or_else(|_| {
            panic!("the active-room candidate should replace the dead predecessor")
        });

    replacement_client_b
        .telepathy
        .join_room(room_members)
        .await
        .expect("the replacement should rejoin through the promoted session");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 2).await;
    wait_for_slot_room_call(&client_a, "client_a after stale room handoff").await;

    replacement_client_b.telepathy.end_call().await;
    client_a.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    wait_for_slot_idle(&replacement_client_b, &peer_b_str).await;
    replacement_client_b.telepathy.shutdown().await;
    client_a.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_replacement_map_mismatch_tears_down_deferred_predecessor() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() > key_b.public() {
            break (key_a, key_b);
        }
    };
    let replacement_key = key_b.clone();
    let newest_key = key_b.clone();
    let contact_a = Contact::new(
        "predecessor-teardown-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "predecessor-teardown-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_a_str = peer_a.to_string();
    let peer_b_str = peer_b.to_string();
    let room_members = sorted_room_members(&contact_a, &contact_b);
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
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
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;

    client_b.telepathy.start_session(&contact_a).await;
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    let (join_a, join_b) = tokio::join!(
        client_a.telepathy.join_room(room_members.clone()),
        client_b.telepathy.join_room(room_members.clone()),
    );
    join_a.expect("client a should join the room");
    join_b.expect("client b should join the room");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 1).await;

    let predecessor = client_a
        .telepathy
        .session(&peer_b)
        .await
        .expect("client a should have the admitted predecessor session");
    let predecessor_id = predecessor.id();

    // Given: a real incoming replacement wins the collision while the predecessor is admitted.
    let replacement_client = build_client(
        relay_map,
        replacement_key,
        vec![contact_a.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    replacement_client.telepathy.start_session(&contact_a).await;
    wait_for_stable_session_pair(
        &client_a,
        &peer_b,
        &replacement_client,
        &peer_a,
        Some(predecessor_id),
    )
    .await;

    let replacement = client_a
        .telepathy
        .session(&peer_b)
        .await
        .expect("client a should install the collision-winning replacement");
    let replacement_id = replacement.id();
    let predecessor_weak = Arc::downgrade(&predecessor);
    let replacement_weak = Arc::downgrade(&replacement);
    drop(replacement);
    drop(predecessor);

    let newest_client = build_client(
        relay_map,
        newest_key,
        vec![contact_a.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    newest_client.telepathy.start_session(&contact_a).await;
    wait_for_stable_session_pair(
        &client_a,
        &peer_b,
        &newest_client,
        &peer_a,
        Some(replacement_id),
    )
    .await;
    let newest_id = client_a.telepathy.session_id(&peer_b).await.unwrap();
    assert_ne!(newest_id, predecessor_id);

    assert_eq!(
        room_leave_count(&call_state_snapshot(&call_states_a), &peer_b_str),
        0
    );
    let remote_predecessor = client_b.telepathy.session_id(&peer_a).await.unwrap();
    assert!(predecessor_weak.upgrade().is_some());

    // Keep the original room member from reconnecting while we check its old leg.
    client_b.session_status_probe.park_connecting();
    replacement_client.telepathy.shutdown().await;
    wait_for_log_line(
        &["session_cleaned_up", &replacement_id.to_string()],
        "the middle session must exit while the third session owns the directory",
    )
    .await;
    wait_for_log_line(
        &["session_cleaned_up", &remote_predecessor.to_string()],
        "the displaced middle session must tear down the original room transport",
    )
    .await;
    assert_eq!(client_b.telepathy.session_id(&peer_a).await, None);
    assert_eq!(
        client_a.telepathy.session_id(&peer_b).await,
        Some(newest_id)
    );

    newest_client
        .telepathy
        .join_room(room_members)
        .await
        .expect("third transport should admit the same room member");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 2).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut poll = tokio::time::interval(Duration::from_millis(25));
        while predecessor_weak.upgrade().is_some() || replacement_weak.upgrade().is_some() {
            poll.tick().await;
        }
    })
    .await
    .expect("both displaced sessions should be released after admission");
    assert_eq!(
        client_a.telepathy.session_id(&peer_b).await,
        Some(newest_id)
    );

    newest_client.telepathy.end_call().await;
    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    client_b.session_status_probe.release_connecting();
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    newest_client.telepathy.shutdown().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reciprocal_room_joins_use_one_canonical_session_without_churn() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() < key_b.public() {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new("canonical-room-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("canonical-room-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_a_str = peer_a.to_string();
    let peer_b_str = peer_b.to_string();
    let members = sorted_room_members(&contact_a, &contact_b);
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let client_a = build_client(
        relay_map,
        key_a,
        vec![],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![],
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

    let (join_a, join_b) = tokio::join!(
        client_a.telepathy.join_room(members.clone()),
        client_b.telepathy.join_room(members),
    );
    join_a.expect("client a should join room");
    join_b.expect("client b should join room");

    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    wait_for_room_join_count(&call_states_a, &peer_b_str, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a_str, 1).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_b_str, 0, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_a_str, 0, Duration::from_secs(1)).await;
    assert_eq!(
        room_join_count(&call_state_snapshot(&call_states_a), &peer_b_str),
        1
    );
    assert_eq!(
        room_join_count(&call_state_snapshot(&call_states_b), &peer_a_str),
        1
    );

    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_reconciles_a_missing_session_without_another_join() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() < key_b.public() {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new("retry-room-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("retry-room-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_a_str = peer_a.to_string();
    let peer_b_str = peer_b.to_string();
    let members = sorted_room_members(&contact_a, &contact_b);
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let client_a = build_client(
        relay_map,
        key_a,
        vec![],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![],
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

    let (join_a, join_b) = tokio::join!(
        client_a.telepathy.join_room(members.clone()),
        client_b.telepathy.join_room(members),
    );
    join_a.expect("client a should join room");
    join_b.expect("client b should join room");
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    wait_for_room_join_count(&call_states_a, &peer_b_str, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a_str, 1).await;

    client_a.telepathy.stop_session(&contact_b).await;

    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    wait_for_room_join_count(&call_states_a, &peer_b_str, 2).await;
    wait_for_room_join_count(&call_states_b, &peer_a_str, 2).await;

    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_teardown_cancels_a_pending_canonical_reconnect() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() < key_b.public() {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new("teardown-room-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("teardown-room-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_a_str = peer_a.to_string();
    let peer_b_str = peer_b.to_string();
    let members = sorted_room_members(&contact_a, &contact_b);
    let client_a = build_client(
        relay_map,
        key_a,
        vec![],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;

    client_a
        .telepathy
        .join_room(members.clone())
        .await
        .expect("client a should join the room before peer b starts");
    // The hang-up must arrive while a reconnect dial for B is pending, so wait until the
    // first dial has failed.
    client_a
        .session_status_probe
        .wait_for(peer_b.as_bytes(), SessionStatus::Inactive)
        .await;
    client_a.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;

    let client_b = build_client(
        relay_map,
        key_b,
        vec![],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    client_b
        .telepathy
        .join_room(members)
        .await
        .expect("client b should join after client a leaves");

    // Longer than two ticks of `ROOM_DIAL_RECONCILE_INTERVAL` (1 s).
    let stability_deadline = tokio::time::Instant::now() + Duration::from_millis(2500);
    loop {
        assert!(
            client_a.telepathy.session(&peer_b).await.is_none(),
            "client a must not reconnect after room teardown"
        );
        assert!(
            client_b.telepathy.session(&peer_a).await.is_none(),
            "client b must not receive a late room reconnection"
        );
        if tokio::time::Instant::now() >= stability_deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// Only some dials run at once, so a member that never answers must not keep its place.
#[tokio::test(flavor = "multi_thread")]
async fn a_silent_room_member_is_given_up_before_its_connection_times_out() {
    // iroh gives a connection up after this long.
    const CONNECTION_TIMEOUT: Duration = Duration::from_secs(30);
    let (client, mut members) = client_and_room_of(1).await;
    let own_key: PublicKey = members[0].parse().unwrap();
    let silent = loop {
        let key = SecretKey::generate().public();
        // The member with the lower key dials.
        if key > own_key {
            break key;
        }
    };
    let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    shared_address_lookup()
        .add_endpoint_info(EndpointAddr::new(silent).with_ip_addr(socket.local_addr().unwrap()));
    members.push(silent.to_string());
    client.telepathy.join_room(members).await.unwrap();
    let status = &client.session_status_probe;
    let connecting = async {
        while status.connecting_count(silent.as_bytes()) == 0 {
            sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), connecting)
        .await
        .expect("the member is dialed");
    let given_up = tokio::time::timeout(
        CONNECTION_TIMEOUT - Duration::from_secs(5),
        status.wait_for(silent.as_bytes(), SessionStatus::Inactive),
    )
    .await;

    client.telepathy.shutdown().await;
    given_up.expect("another member could have had this dial's place");
}

/// The contact row offers no way to connect while it shows a dial.
#[tokio::test(flavor = "multi_thread")]
async fn leaving_a_room_ends_the_connecting_status_of_a_member_still_being_dialed() {
    init_test_tracing();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let mut keys = [SecretKey::generate(), SecretKey::generate()];
    keys.sort_by_key(SecretKey::public);
    let [key_a, key_b] = keys;
    let contact = |name: &str, key: &SecretKey| {
        Contact::new(name.to_string(), key.public().to_string()).unwrap()
    };
    let (contact_a, contact_b) = (contact("Amara Okafor", &key_a), contact("Björn", &key_b));
    let peer_b = contact_b.get_peer_id();
    let client = async |key, contacts| {
        let host = MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        );
        build_client(
            shared_relay_map(),
            key,
            contacts,
            &codec_config,
            host,
            Arc::default(),
        )
        .await
    };
    let client_a = client(key_a, vec![contact_b.clone()]).await;
    let client_b = client(key_b, vec![contact_a.clone()]).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    // Its address stays known, so a dial waits for an answer that never comes.
    client_b.telepathy.shutdown().await;
    let status = &client_a.session_status_probe;
    status
        .wait_for(peer_b.as_bytes(), SessionStatus::Inactive)
        .await;
    client_a
        .telepathy
        .join_room(sorted_room_members(&contact_a, &contact_b))
        .await
        .unwrap();
    status
        .wait_for(peer_b.as_bytes(), SessionStatus::Connecting)
        .await;

    client_a.telepathy.end_call().await;

    let over = tokio::time::timeout(
        Duration::from_secs(10),
        status.wait_for(peer_b.as_bytes(), SessionStatus::Inactive),
    )
    .await;
    client_a.telepathy.shutdown().await;
    over.expect("nothing dials the contact any more, and it still shows as connecting");
}

/// The member answers after the user has left, while the room still closes the microphone
/// and the manager has not cancelled the dial yet.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_answers_after_the_user_left_ends_its_connecting_status() {
    init_test_tracing();
    let mut keys = [SecretKey::generate(), SecretKey::generate()];
    keys.sort_by_key(SecretKey::public);
    let [key, member_key] = keys;
    let (me, member) = (key.public(), member_key.public());
    let microphone = OutputOpenGate::default();
    let client = Arc::new(
        build_client(
            shared_relay_map(),
            key,
            vec![],
            &CodecConfig::new(true, true, 5.0),
            CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
                .with_input_close_gate(microphone.clone()),
            Arc::default(),
        )
        .await,
    );
    let endpoint = bind_scripted_peer(shared_relay_map(), member_key).await;
    shared_address_lookup().add_endpoint_info(endpoint.addr());
    client
        .telepathy
        .join_room(vec![me.to_string(), member.to_string()])
        .await
        .unwrap();
    let dial = tokio::time::timeout(Duration::from_secs(10), endpoint.accept())
        .await
        .expect("the member is dialed")
        .unwrap();

    let leaving = tokio::spawn({
        let client = Arc::clone(&client);
        async move { client.telepathy.end_call().await }
    });
    let closing = microphone.clone();
    tokio::task::spawn_blocking(move || closing.wait_until_entered())
        .await
        .unwrap();
    let _ = dial.accept().unwrap().await;

    let over = tokio::time::timeout(
        Duration::from_secs(5),
        client
            .session_status_probe
            .wait_for(member.as_bytes(), SessionStatus::Inactive),
    )
    .await;
    microphone.release();
    leaving.await.unwrap();
    client.telepathy.shutdown().await;
    endpoint.close().await;
    over.expect("the dial is over, and the member still shows as connecting");
}

#[tokio::test(flavor = "multi_thread")]
async fn direct_start_terminalizes_while_room_dial_is_in_flight() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() < key_b.public() {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new("coalesced-room-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("coalesced-room-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id();
    let members = sorted_room_members(&contact_a, &contact_b);
    let client_a = build_client_with(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
        CallbackSpec::default(),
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
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;

    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    client_b.telepathy.shutdown().await;
    client_a
        .session_status_probe
        .wait_for(peer_b.as_bytes(), SessionStatus::Inactive)
        .await;
    client_a.session_status_probe.park_connecting();
    client_a
        .telepathy
        .join_room(members)
        .await
        .expect("client a should join while client b is offline");
    client_a
        .session_status_probe
        .wait_for(peer_b.as_bytes(), SessionStatus::Connecting)
        .await;

    client_a.telepathy.start_session(&contact_b).await;
    let direct_availability = tokio::time::timeout(
        Duration::from_secs(5),
        client_a.telepathy.start_call(&contact_b),
    )
    .await;

    client_a.session_status_probe.release_connecting();
    client_a.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a).await;
    client_a.telepathy.shutdown().await;

    let direct_result = direct_availability
        .expect("room-coalesced direct availability must terminalize through session_manager");
    assert!(
        direct_result.is_err(),
        "an offline room peer must not produce a callable session"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn room_retries_when_the_canonical_peer_starts_late() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() < key_b.public() {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new("late-room-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("late-room-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_a_str = peer_a.to_string();
    let peer_b_str = peer_b.to_string();
    let members = sorted_room_members(&contact_a, &contact_b);
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let client_a = build_client(
        relay_map,
        key_a,
        vec![],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
    )
    .await;

    client_a
        .telepathy
        .join_room(members.clone())
        .await
        .expect("client a should join before peer b starts");
    sleep(Duration::from_millis(300)).await;

    let client_b = build_client(
        relay_map,
        key_b,
        vec![],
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
    client_b
        .telepathy
        .join_room(members)
        .await
        .expect("client b should join once it starts");

    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    wait_for_room_join_count(&call_states_a, &peer_b_str, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a_str, 1).await;

    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_goodbye_rearms_a_persistent_session_for_peer_rejoin() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() < key_b.public() {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new("goodbye-room-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("goodbye-room-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_a_str = peer_a.to_string();
    let peer_b_str = peer_b.to_string();
    let members = sorted_room_members(&contact_a, &contact_b);
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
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
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    let (join_a, join_b) = tokio::join!(
        client_a.telepathy.join_room(members.clone()),
        client_b.telepathy.join_room(members.clone()),
    );
    join_a.expect("client a should join room");
    join_b.expect("client b should join room");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a_str, 1).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_b_str, 0, Duration::from_millis(500)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_a_str, 0, Duration::from_millis(500)).await;
    assert_eq!(
        room_join_count(&call_state_snapshot(&call_states_a), &peer_b_str),
        1
    );
    assert_eq!(
        room_join_count(&call_state_snapshot(&call_states_b), &peer_a_str),
        1
    );

    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    wait_for_room_leave_count(&call_states_a, &peer_b_str, 1).await;
    assert!(
        client_a.telepathy.session(&peer_b).await.is_some(),
        "client a should retain the direct session after room goodbye"
    );

    client_b
        .telepathy
        .join_room(members)
        .await
        .expect("client b should rejoin the room");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 2).await;
    wait_for_room_join_count(&call_states_b, &peer_a_str, 2).await;
    wait_for_no_extra_room_leave(&call_states_a, &peer_b_str, 1, Duration::from_millis(500)).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_a_str, 0, Duration::from_millis(500)).await;
    assert_eq!(
        room_join_count(&call_state_snapshot(&call_states_a), &peer_b_str),
        2
    );
    assert_eq!(
        room_join_count(&call_state_snapshot(&call_states_b), &peer_a_str),
        2
    );

    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_reconcile_discards_stale_generation_after_teardown() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() < key_b.public() {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new(
        "reconcile-teardown-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "reconcile-teardown-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let peer_a_str = peer_a.to_string();
    let peer_b_str = peer_b.to_string();
    let members = sorted_room_members(&contact_a, &contact_b);
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_b = PendingAcceptProbe::default();
    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client_with(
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
        CallbackSpec {
            accept_probe: Some(accept_probe_b.clone()),
            ..Default::default()
        },
    )
    .await;

    let (join_a, join_b) = tokio::join!(
        client_a.telepathy.join_room(members.clone()),
        client_b.telepathy.join_room(members.clone()),
    );
    join_a.expect("client a should join the initial room");
    join_b.expect("client b should join the initial room");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a_str, 1).await;

    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    let old_generation = client_a.telepathy.current_room_generation().await.unwrap();
    let old_a_session = client_a.telepathy.session_id(&peer_b).await.unwrap();
    let old_b_session = client_b.telepathy.session_id(&peer_a).await.unwrap();
    let successful_dials = ["room_connect_succeeded", &peer_b_str];

    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    wait_for_room_leave_count(&call_states_a, &peer_b_str, 1).await;

    // Removing the retained session makes reconciliation launch a real dial
    // for the old generation. Leave while it runs. It may connect just before.
    client_a.telepathy.stop_session(&contact_b).await;
    client_a
        .session_status_probe
        .wait_for(peer_b.as_bytes(), SessionStatus::Connecting)
        .await;
    wait_for_log_line(
        &["session_cleaned_up", &old_b_session.to_string()],
        "the original room transport must finish on the remote",
    )
    .await;
    client_a.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    assert_eq!(client_a.telepathy.current_room_generation().await, None);

    // From here on the obsolete dial must not connect, and no session of it may stay.
    let dials_at_the_end = log_lines_containing(&successful_dials).len();
    sleep(Duration::from_millis(500)).await;
    assert_eq!(
        log_lines_containing(&successful_dials).len(),
        dials_at_the_end
    );
    assert_eq!(client_a.telepathy.session_id(&peer_b).await, None);
    assert_eq!(client_b.telepathy.session_id(&peer_a).await, None);

    let (rejoin_a, rejoin_b) = tokio::join!(
        client_a.telepathy.join_room(members.clone()),
        client_b.telepathy.join_room(members),
    );
    rejoin_a.expect("client a should immediately rejoin after the gated reconcile");
    rejoin_b.expect("client b should immediately rejoin after the gated reconcile");
    wait_for_room_join_count(&call_states_a, &peer_b_str, 2).await;
    wait_for_room_join_count(&call_states_b, &peer_a_str, 2).await;
    wait_for_slot_room_call(&client_a, "client a after gated reconcile rejoin").await;
    wait_for_slot_room_call(&client_b, "client b after gated reconcile rejoin").await;

    assert_ne!(
        client_a.telepathy.current_room_generation().await.unwrap(),
        old_generation
    );
    assert_ne!(
        client_a.telepathy.session_id(&peer_b).await.unwrap(),
        old_a_session
    );

    assert_eq!(
        accept_probe_b.opened.load(Relaxed),
        0,
        "client b must not receive a ghost direct-call prompt"
    );
    for (label, states) in [
        ("client a", call_state_snapshot(&call_states_a)),
        ("client b", call_state_snapshot(&call_states_b)),
    ] {
        assert!(
            !states
                .iter()
                .any(|state| matches!(state, CallState::CallEnded(_, _))),
            "{label} must not observe a terminal direct-call state; states={states:?}"
        );
    }

    client_a.telepathy.end_call().await;
    client_b.telepathy.end_call().await;
    wait_for_slot_idle(&client_a, &peer_a_str).await;
    wait_for_slot_idle(&client_b, &peer_b_str).await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn six_peer_room_builds_the_canonical_mesh() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let mut identities: Vec<_> = (0..6).map(|_| SecretKey::generate()).collect();
    identities.sort_by_key(|identity| identity.public());
    let contacts: Vec<_> = identities
        .iter()
        .enumerate()
        .map(|(index, identity)| {
            Contact::new(
                format!("six-peer-room-{index}"),
                identity.public().to_string(),
            )
            .expect("contact invalid")
        })
        .collect();
    let peers: Vec<_> = contacts.iter().map(Contact::get_peer_id).collect();
    let peer_strings: Vec<_> = peers.iter().map(ToString::to_string).collect();
    let members = peer_strings.clone();
    let call_states: Vec<_> = (0..contacts.len())
        .map(|_| Arc::new(Mutex::new(Vec::new())))
        .collect();
    let mut clients = Vec::with_capacity(contacts.len());

    for (identity, states) in identities.into_iter().zip(call_states.iter().cloned()) {
        clients.push(
            build_client(
                relay_map,
                identity,
                vec![],
                &codec_config,
                MockAudioHost::new(
                    MockAudioInput::default(),
                    DEFAULT_SAMPLE_RATE,
                    MockAudioOutput,
                    DEFAULT_SAMPLE_RATE,
                ),
                states,
            )
            .await,
        );
    }

    for client in &clients {
        client
            .telepathy
            .join_room(members.clone())
            .await
            .expect("client should join six-peer room");
    }

    for (index, client) in clients.iter().enumerate() {
        for (other_index, peer) in peer_strings.iter().enumerate() {
            if index != other_index {
                wait_for_room_join_count(&call_states[index], peer, 1).await;
            }
        }
        for (other_index, peer) in peers.iter().enumerate() {
            assert_eq!(
                client.telepathy.session_id(peer).await.is_some(),
                index != other_index,
                "each six-peer member should retain exactly the other canonical sessions"
            );
        }
    }
    wait_for_no_extra_room_leave(
        &call_states[0],
        &peer_strings[1],
        0,
        Duration::from_millis(500),
    )
    .await;
    sleep(Duration::from_millis(500)).await;
    for (index, states) in call_states.iter().enumerate() {
        let snapshot = call_state_snapshot(states);
        for (other_index, peer) in peer_strings.iter().enumerate() {
            if index != other_index {
                assert_eq!(room_join_count(&snapshot, peer), 1);
                assert_eq!(room_leave_count(&snapshot, peer), 0);
            }
        }
    }

    for client in &clients {
        client.telepathy.end_call().await;
    }
    for (client, peer) in clients.iter().zip(peer_strings.iter()) {
        wait_for_slot_idle(client, peer).await;
        client.telepathy.shutdown().await;
    }
}

/// Bob's microphone closes slowly, which keeps his room controller in its teardown. His
/// first shutdown is dropped while it joins the controller, as a frontend does when it
/// times out. The retried one must still wait for the controller.
#[tokio::test(flavor = "multi_thread")]
async fn retried_shutdown_still_joins_a_room_controller_a_cancelled_shutdown_was_joining() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("Ifeoma Nwachukwu".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("Søren Kierkegaard".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_b = contact_b.get_peer_id().to_string();
    let members = sorted_room_members(&contact_a, &contact_b);

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let microphone_b = OutputOpenGate::default();
    // Closes the device if an assertion fails, so the shutdown guard can finish.
    struct ReleaseOnDrop(OutputOpenGate);
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            self.0.release();
        }
    }
    let _release_gate = ReleaseOnDrop(microphone_b.clone());
    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
            .with_input_close_gate(microphone_b.clone()),
        call_states_b.clone(),
    )
    .await;
    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };
    // Declared after the guard so it drops first: the microphone closes before the
    // guard's shutdown waits on the controller.
    let _release_gate = _release_gate;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    let (join_a, join_b) = tokio::join!(
        client_a.telepathy.join_room(members.clone()),
        client_b.telepathy.join_room(members),
    );
    join_a.expect("alice should join the room");
    join_b.expect("bob should join the room");
    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;

    // Bob's first shutdown reaches the controller join and is dropped there.
    let joins_before = log_lines_containing(&["shutdown_joining_room_controllers"]).len();
    // Boxed: the shutdown future is deep enough to overflow the query depth
    // limit when nested inside `select!`.
    let first = Box::pin(client_b.telepathy.shutdown());
    tokio::select! {
        () = first => {
            panic!("precondition: bob's shutdown waits for his room controller to close the microphone")
        }
        () = wait_for_log_line_count(
            &["shutdown_joining_room_controllers"],
            joins_before + 1,
            "bob's shutdown must reach the room controller join",
        ) => {}
    }
    let closing = microphone_b.clone();
    tokio::task::spawn_blocking(move || closing.wait_until_entered())
        .await
        .unwrap();

    let mut retried = Box::pin(client_b.telepathy.shutdown());
    let early = tokio::time::timeout(Duration::from_secs(1), &mut retried).await;
    assert!(
        early.is_err(),
        "BUG: a retried shutdown returned while the room controller that the cancelled \
         shutdown was joining still closed its microphone; bob's call slot is {:?}",
        client_b.telepathy.call_slot().current()
    );

    microphone_b.release();
    tokio::time::timeout(Duration::from_secs(15), &mut retried)
        .await
        .expect("the retried shutdown returns once bob's room controller has finished");
    assert_eq!(
        client_b.telepathy.call_slot().current(),
        CallSlotState::Idle,
        "the retried shutdown must return only after bob's room controller released the slot"
    );

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.shutdown().await;
}

/// SESS-03 with two real apps: A joins a room with B while B calls A.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_real_apps_agree_on_the_kind_of_a_crossed_call() {
    let apps = TwoApps::connected().await;
    let peer_a = apps.contact_a.get_peer_id().to_string();
    let peer_b = apps.contact_b.get_peer_id().to_string();
    let members = vec![peer_a.clone(), peer_b.clone()];
    let mut mixed = Vec::new();
    for round in 0..CROSSING_ROUNDS {
        let offset = Duration::from_micros(500 * round);
        let (joined, called) = tokio::join!(apps.a.telepathy.join_room(members.clone()), async {
            sleep(offset).await;
            apps.b.telepathy.start_call(&apps.contact_a).await
        });
        sleep(Duration::from_millis(300)).await;
        let slots = apps.slots();
        let states_a = call_state_snapshot(&apps.states_a);
        let states_b = call_state_snapshot(&apps.states_b);
        if joined.is_ok()
            && called.is_ok()
            && slots == (CallSlotState::RoomCall, CallSlotState::ActiveDirect)
            && room_join_count(&states_a, &peer_b) > 0
        {
            mixed.push((offset, states_a, states_b));
        }
        apps.end_round().await;
    }
    apps.shut_down().await;
    assert!(
        mixed.is_empty(),
        "A was in a room with B while B was in a direct call with A: {mixed:?}"
    );
}

/// SESS-03 with two real apps: each joins a different room that lists both of them.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_real_apps_in_different_rooms_do_not_join_each_other() {
    let apps = TwoApps::connected().await;
    let peer_a = apps.contact_a.get_peer_id().to_string();
    let peer_b = apps.contact_b.get_peer_id().to_string();
    let third = SecretKey::generate().public().to_string();
    let room_a = vec![peer_a.clone(), peer_b.clone()];
    let room_b = vec![peer_a.clone(), peer_b.clone(), third];
    let mut mixed = Vec::new();
    for round in 0..CROSSING_ROUNDS {
        let offset = Duration::from_micros(500 * round);
        let (joined_a, joined_b) =
            tokio::join!(apps.a.telepathy.join_room(room_a.clone()), async {
                sleep(offset).await;
                apps.b.telepathy.join_room(room_b.clone()).await
            });
        joined_a.unwrap();
        joined_b.unwrap();
        sleep(Duration::from_millis(300)).await;
        let a_saw_b = room_join_count(&call_state_snapshot(&apps.states_a), &peer_b);
        let b_saw_a = room_join_count(&call_state_snapshot(&apps.states_b), &peer_a);
        if a_saw_b + b_saw_a > 0 {
            mixed.push((offset, a_saw_b, b_saw_a));
        }
        apps.end_round().await;
    }
    apps.shut_down().await;
    assert!(
        mixed.is_empty(),
        "members of two different rooms joined each other: {mixed:?}"
    );
}

/// A session reports its connection when that changes, and again when it becomes the
/// contact's session once more, because the frontend heard the replacement's in between.
#[tokio::test(flavor = "multi_thread")]
async fn sess_06_a_restored_room_session_reports_its_connection_again() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    // The replacement is an incoming connection, which wins only when the local peer
    // sorts after the remote one.
    let (key_a, key_b) = loop {
        let keys = (SecretKey::generate(), SecretKey::generate());
        if keys.0.public() > keys.1.public() {
            break keys;
        }
    };
    let replacement_key = key_b.clone();
    let contact_a = Contact::new("Ingrid Sørensen".into(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Tomás Ó Briain".into(), key_b.public().to_string()).unwrap();
    let (peer_a, peer_b) = (contact_a.get_peer_id(), contact_b.get_peer_id());
    let room_members = sorted_room_members(&contact_a, &contact_b);
    let host = || {
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        )
    };
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        host(),
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        host(),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .unwrap();
    client_b.telepathy.join_room(room_members).await.unwrap();
    wait_for_room_join_count(&call_states_a, &peer_b.to_string(), 1).await;
    let room_session = client_a.telepathy.session_id(&peer_b).await.unwrap();

    // The monitor samples every second. With nothing changed it has nothing to tell.
    let statuses = &client_a.session_status_probe;
    let reports = |within| statuses.wait_for_connected_count(peer_b.as_bytes(), usize::MAX, within);
    let settled = reports(Duration::from_millis(1_500)).await;
    assert!(settled >= 1, "the session reported its connection once");
    assert_eq!(
        reports(Duration::from_millis(2_500)).await,
        settled,
        "an unchanged connection must not be reported again"
    );

    let replacement = build_client(
        relay_map,
        replacement_key,
        vec![contact_a.clone()],
        &codec_config,
        host(),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    replacement.telepathy.start_session(&contact_a).await;
    wait_for_stable_session_pair(
        &client_a,
        &peer_b,
        &replacement,
        &peer_a,
        Some(room_session),
    )
    .await;
    let replaced = statuses
        .wait_for_connected_count(peer_b.as_bytes(), settled + 1, Duration::from_secs(5))
        .await;
    assert_eq!(
        replaced,
        settled + 1,
        "the replacement reports its own connection once"
    );

    replacement.telepathy.shutdown().await;
    wait_for_stable_session_pair(&client_a, &peer_b, &client_b, &peer_a, None).await;
    assert_eq!(
        client_a.telepathy.session_id(&peer_b).await,
        Some(room_session),
        "precondition: the room session has the contact's entry again"
    );
    let restored = statuses
        .wait_for_connected_count(peer_b.as_bytes(), replaced + 1, Duration::from_secs(5))
        .await;
    assert_eq!(
        restored,
        replaced + 1,
        "the restored session must report its connection again, once"
    );
    assert_eq!(
        reports(Duration::from_millis(2_500)).await,
        restored,
        "and not again while nothing changes"
    );

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// A client and the member list of a room with `size` members including it.
async fn client_and_room_of(
    size: usize,
) -> (
    ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    Vec<String>,
) {
    init_test_tracing();
    let identity = SecretKey::generate();
    let mut members = vec![identity.public().to_string()];
    members.extend((1..size).map(|_| SecretKey::generate().public().to_string()));
    let client = build_client(
        shared_relay_map(),
        identity,
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    (client, members)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_room_over_the_member_limit_is_refused() {
    let (client, members) = client_and_room_of(MAX_ROOM_MEMBERS + 1).await;

    let joined = client.telepathy.join_room(members).await;

    assert_eq!(
        joined.map_err(|error| error.to_string()),
        Err("A room can have at most 256 members".to_string())
    );
    assert_call_slot_idle(&client, "a refused room leaves the call slot free");
    client.telepathy.shutdown().await;
}

/// Without the member, this client would wait in a room that nobody else computes.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_with_a_member_id_that_cannot_be_read_is_refused() {
    let (client, members) = client_and_room_of(3).await;
    for unreadable in ["", "Björn", &members[1][1..]] {
        let mut members = members.clone();
        members[2] = unreadable.to_string();

        let joined = client.telepathy.join_room(members).await;

        assert!(joined.is_err(), "{unreadable:?} was left out: {joined:?}");
        assert_call_slot_idle(&client, "a refused room leaves the call slot free");
    }
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_room_at_the_member_limit_joins() {
    let (client, members) = client_and_room_of(MAX_ROOM_MEMBERS).await;

    client
        .telepathy
        .join_room(members)
        .await
        .expect("a full room joins");

    wait_for_slot_room_call(&client, "a full room").await;
    client.telepathy.end_call().await;
    assert_call_slot_idle(&client, "leaving the full room frees the call slot");
    client.telepathy.shutdown().await;
}

/// The room hash the app sends for `members` (`room_hash` in
/// `room/registry.rs`).
pub(super) fn room_hash(members: &[PublicKey]) -> u64 {
    members.iter().fold(0, |hash, member| {
        let mut hasher = DefaultHasher::new();
        member.hash(&mut hasher);
        hash ^ hasher.finish()
    })
}

pub(super) fn room_offer(room_hash: u64, offer_id: u64) -> ScriptedControl {
    ScriptedControl::Hello {
        ringtone: None,
        sample_rate: 48_000,
        codec_enabled: true,
        vbr: true,
        residual_bits: 5.0,
        room_hash: Some(room_hash),
        offer_id,
    }
}

/// The unsaved member sorts first, so it dials. Sends what `before` makes of the room
/// hash and then the room offer, and returns the answer to that offer and whether the
/// connection stayed open.
async fn offer_from_an_unsaved_member(
    before: impl FnOnce(u64) -> Vec<ScriptedControl>,
) -> (String, bool) {
    init_test_tracing();
    let (member_key, user_key) = loop {
        let keys = (SecretKey::generate(), SecretKey::generate());
        if keys.0.public() < keys.1.public() {
            break keys;
        }
    };
    let (member, user) = (member_key.public(), user_key.public());
    let client = build_client(
        shared_relay_map(),
        user_key,
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    client
        .telepathy
        .join_room(vec![member.to_string(), user.to_string()])
        .await
        .unwrap();
    let hash = room_hash(&[member, user]);
    let mut messages = before(hash);
    messages.push(room_offer(hash, 0x0900_0000_0000_0001));
    let mut messages = messages.into_iter();
    let endpoint = bind_scripted_peer(shared_relay_map(), member_key).await;
    let first = messages.next().expect("the offer is always sent");
    let (connection, mut send, mut recv) = open_scripted_session_with(&endpoint, user, first).await;
    for message in messages {
        sleep(Duration::from_millis(50)).await;
        let frame = tokio_util::bytes::Bytes::from(message.write_to_vec().unwrap());
        _ = send.send(frame).await;
    }
    // The app may close the stream instead of answering, so read raw frames.
    let answer = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match recv.next().await {
                Some(Ok(frame)) => {
                    let message = ScriptedControl::read_from_buffer(&frame[..]).unwrap();
                    if message != ScriptedControl::KeepAlive {
                        break format!("{message:?}");
                    }
                }
                Some(Err(error)) => break format!("stream error: {error}"),
                None => break "stream finished".to_string(),
            }
        }
    })
    .await
    .unwrap_or_else(|_| "no answer".to_string());
    let open = connection.close_reason().is_none();
    client.telepathy.shutdown().await;
    endpoint.close().await;
    (answer, open)
}

/// SESS-09: the member's offer comes first and is accepted. The app's own first keepalive
/// tick must not end the session while that offer waits to be read.
#[tokio::test(flavor = "multi_thread")]
async fn sess_09_an_unsaved_members_first_offer_is_accepted() {
    let (answer, _) = offer_from_an_unsaved_member(|_| Vec::new()).await;
    assert!(answer.starts_with("HelloAck"), "{answer}");
}

/// SESS-09: a keepalive ahead of the offer must not end the member's session. A dialer
/// writes one there when its keepalive timer wins over its room reconcile.
#[tokio::test(flavor = "multi_thread")]
async fn sess_09_a_keepalive_before_the_offer_keeps_an_unsaved_members_session() {
    let (answer, open) = offer_from_an_unsaved_member(|_| vec![ScriptedControl::KeepAlive]).await;
    assert!(
        answer.starts_with("HelloAck"),
        "the member's session ended on a keepalive: {answer:?}, connection open {open}"
    );
}

/// SESS-09: an offer the member withdrew before the app read it is discarded, and its next
/// offer on the same connection is accepted.
#[tokio::test(flavor = "multi_thread")]
async fn sess_09_a_withdrawn_offer_keeps_an_unsaved_members_session() {
    const WITHDRAWN: u64 = 0x0900_0000_0000_0002;
    let (answer, open) = offer_from_an_unsaved_member(|hash| {
        vec![
            ScriptedControl::Withdraw {
                offer_id: WITHDRAWN,
            },
            room_offer(hash, WITHDRAWN),
        ]
    })
    .await;
    assert!(
        answer.starts_with("HelloAck"),
        "the member's session ended on a withdrawn offer: {answer:?}, connection open {open}"
    );
}
/// The member gives up on its offer while the answer is still on its way, and offers the
/// room again later. The room that let it in has to notice, or it would show a member that
/// is gone and leave every later offer unanswered.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_withdraws_an_accepted_offer_leaves_and_can_join_again() {
    const FIRST: u64 = 0x2700_0000_0000_0001;
    const SECOND: u64 = 0x2700_0000_0000_0002;
    init_test_tracing();
    let mut keys = [SecretKey::generate(), SecretKey::generate()];
    // The user yields when its own offer crosses one of the member.
    keys.sort_by_key(SecretKey::public);
    let [user_key, member_key] = keys;
    let (user, member) = (user_key.public(), member_key.public());
    let contact = Contact::new("Noor El-Amin".to_string(), member.to_string()).unwrap();
    let states = Arc::new(Mutex::new(Vec::new()));
    let client = build_client(
        shared_relay_map(),
        user_key,
        vec![contact],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        states.clone(),
    )
    .await;
    let mut peer = ScriptedPeer::dial(shared_relay_map(), member_key, user).await;
    client
        .telepathy
        .join_room(vec![user.to_string(), member.to_string()])
        .await
        .unwrap();
    let hash = room_hash(&[user, member]);
    let member = member.to_string();
    peer.send(room_offer(hash, FIRST)).await;
    wait_for_room_join_count(&states, &member, 1).await;

    // Only the offer that let the member in counts.
    peer.withdraw_unknown_offer(SECOND).await;
    peer.send(ScriptedControl::KeepAlive).await;
    wait_for_no_extra_room_leave(&states, &member, 0, Duration::from_millis(300)).await;
    peer.send(ScriptedControl::Withdraw { offer_id: FIRST })
        .await;
    wait_for_room_leave_count(&states, &member, 1).await;

    peer.send(room_offer(hash, SECOND)).await;
    wait_for_room_join_count(&states, &member, 2).await;
    client.telepathy.shutdown().await;
}

/// The member has a session but is not in the room yet. Only this client's offers bring it
/// in if its own one gets lost.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_refuses_the_room_is_offered_it_again_with_a_growing_pause() {
    init_test_tracing();
    let mut keys = [SecretKey::generate(), SecretKey::generate()];
    keys.sort_by_key(SecretKey::public);
    let [user_key, member_key] = keys;
    let (user, member) = (user_key.public(), member_key.public());
    let contact = Contact::new("Amélie Dubois".to_string(), member.to_string()).unwrap();
    let stranger = SecretKey::generate().public();
    let stranger = Contact::new("Diego Ruiz".to_string(), stranger.to_string()).unwrap();
    let client = build_client(
        shared_relay_map(),
        user_key,
        vec![contact.clone()],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    let mut peer = ScriptedPeer::dial(shared_relay_map(), member_key, user).await;
    client
        .telepathy
        .join_room(vec![user.to_string(), member.to_string()])
        .await
        .unwrap();

    let mut offers = 0;
    let refuse_all = async {
        loop {
            if peer.next_frame().await == ScriptedFrame::Hello {
                offers += 1;
                peer.refuse_offer_as_busy().await;
            }
        }
    };
    // Removing any contact makes the manager look at the room again.
    let reconcile = async {
        loop {
            client.remove_contact(&stranger).await;
            sleep(Duration::from_millis(50)).await;
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(refuse_all, reconcile)
    })
    .await;

    // The pauses double from 100 ms.
    assert!((3..=9).contains(&offers), "{offers} offers in 3 seconds");
    client.telepathy.shutdown().await;
}
/// The frontend shows a room until it hears that it has ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_that_ends_with_its_manager_lifetime_is_reported() {
    init_test_tracing();
    let states = Arc::new(Mutex::new(Vec::new()));
    let key = SecretKey::generate();
    let members = [key.public(), SecretKey::generate().public()];
    let client = build_client_with(
        shared_relay_map(),
        key,
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        states.clone(),
        CallbackSpec {
            lifecycle: ManagerLifecycle::Restartable,
            ..Default::default()
        },
    )
    .await;
    client
        .telepathy
        .join_room(members.map(|member| member.to_string()).to_vec())
        .await
        .unwrap();
    wait_for_slot_room_call(&client, "the room is joined").await;

    client
        .telepathy
        .set_identity(&SecretKey::generate().to_bytes(), vec![], vec![])
        .await
        .unwrap();

    wait_for_slot_idle(&client, "the room ends with the lifetime").await;
    client.telepathy.shutdown().await;
    let ended = call_state_snapshot(&states)
        .iter()
        .filter(|state| matches!(state, CallState::CallEnded(..)))
        .count();
    assert_eq!(ended, 1, "the room is reported once");
}
/// The member's session began while it was no contact. It outlives the room and its end is
/// reported, like that of any other contact.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_saved_during_the_room_keeps_its_session_and_shows_its_end() {
    init_test_tracing();
    let mut keys = [SecretKey::generate(), SecretKey::generate()];
    // The member dials, so that no redial of the user reports a status.
    keys.sort_by_key(SecretKey::public);
    let members = keys.each_ref().map(|key| key.public().to_string());
    let member = Contact::new("Yusuf Demir".to_string(), members[0].clone()).unwrap();
    let me = Contact::new("Ingrid Solberg".to_string(), members[1].clone()).unwrap();
    let mut clients = Vec::new();
    for key in keys {
        let client = build_client(
            shared_relay_map(),
            key,
            vec![],
            &CodecConfig::new(true, true, 5.0),
            MockAudioHost::new(
                MockAudioInput::default(),
                DEFAULT_SAMPLE_RATE,
                MockAudioOutput,
                DEFAULT_SAMPLE_RATE,
            ),
            Arc::new(Mutex::new(Vec::new())),
        )
        .await;
        client.telepathy.join_room(members.to_vec()).await.unwrap();
        clients.push(client);
    }
    let [other, user] = &clients[..] else {
        unreachable!()
    };
    let statuses = &user.session_status_probe;
    let peer = member.get_peer_id();
    let connected = SessionStatus::Connected {
        relayed: false,
        remote_address: String::new(),
    };
    statuses.wait_for(peer.as_bytes(), connected).await;
    let session = user.telepathy.session_id(&peer).await;
    assert!(session.is_some());

    user.telepathy.update_contact(&member);
    other.telepathy.update_contact(&me);
    user.telepathy.end_call().await;
    sleep(Duration::from_secs(1)).await;
    assert_eq!(user.telepathy.session_id(&peer).await, session);
    let ended = log_lines_containing(&["session_room_only_room_ended", &peer.to_string()]);
    assert!(ended.len() <= 1, "the session keeps ending with the room");

    other.telepathy.shutdown().await;
    tokio::time::timeout(
        Duration::from_secs(20),
        statuses.wait_for(peer.as_bytes(), SessionStatus::Inactive),
    )
    .await
    .expect("the contact still shows as connected");
    user.telepathy.shutdown().await;
}
/// The room's controller still closes the microphone while the manager lifetime that ended
/// it, the next one and the shutdown each end the room.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_that_closes_slowly_reports_its_end_once_at_shutdown() {
    init_test_tracing();
    let states = Arc::new(Mutex::new(Vec::new()));
    let key = SecretKey::generate();
    let members = [key.public(), SecretKey::generate().public()];
    let microphone = OutputOpenGate::default();
    let client = Arc::new(
        build_client_with(
            shared_relay_map(),
            key,
            vec![],
            &CodecConfig::new(true, true, 5.0),
            CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
                .with_input_close_gate(microphone.clone()),
            states.clone(),
            CallbackSpec {
                lifecycle: ManagerLifecycle::Restartable,
                ..Default::default()
            },
        )
        .await,
    );
    client
        .telepathy
        .join_room(members.map(|member| member.to_string()).to_vec())
        .await
        .unwrap();

    client
        .telepathy
        .set_identity(&SecretKey::generate().to_bytes(), vec![], vec![])
        .await
        .unwrap();
    let closing = microphone.clone();
    tokio::task::spawn_blocking(move || closing.wait_until_entered())
        .await
        .unwrap();
    let shutdown = tokio::spawn({
        let client = Arc::clone(&client);
        async move { client.telepathy.shutdown().await }
    });
    wait_for_log_line(
        &["shutdown_joining_room_controllers"],
        "the shutdown waits for the room",
    )
    .await;
    let ended = |state: &CallState| matches!(state, CallState::CallEnded(..));
    let early = call_state_snapshot(&states).iter().any(ended);
    microphone.release();
    shutdown.await.unwrap();

    assert!(!early, "the room still closes its microphone");
    let reports = call_state_snapshot(&states)
        .into_iter()
        .filter(ended)
        .count();
    assert_eq!(reports, 1);
}
