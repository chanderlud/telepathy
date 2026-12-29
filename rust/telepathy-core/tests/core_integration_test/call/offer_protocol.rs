//! Offer-scoped answers and withdrawals, and the one deadline each side keeps per offer.
//! The peer under test is real and the other one is usually scripted.

use crate::common::{
    CallbackSpec, ClientHarness, DEFAULT_SAMPLE_RATE, PendingAcceptProbe, assert_call_slot_idle,
    build_client, build_client_with, build_client_with_accept_probe, call_state_snapshot,
    init_test_tracing, log_lines_containing, shared_address_lookup, shared_relay_map,
    wait_for_connected, wait_for_log_line, wait_for_sessions, wait_for_slot_idle,
};
use crate::scripted_peer::{
    ScriptedControl, ScriptedRecv, ScriptedRejectReason, ScriptedSend, accept_scripted_stream,
    bind_scripted_peer, bind_scripted_peer_with_alpn, open_scripted_session,
    open_scripted_session_with, read_scripted_control, read_scripted_control_within,
    send_scripted_control, write_without_pause,
};
use futures_util::{SinkExt, StreamExt};
use iroh::endpoint::Connection;
use iroh::{Endpoint, EndpointAddr, PublicKey, SecretKey};
use speedy::Readable;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};
use tokio::time::{Instant, sleep};

/// The callee's window for an offer, from the moment it first receives the
/// `Hello` (`HELLO_TIMEOUT` in `internal.rs`).
const CALLEE_OFFER_WINDOW: Duration = Duration::from_secs(10);

/// `HELLO_TIMEOUT` in `internal.rs`.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// How much longer than the callee the caller waits, so expiry is normally
/// decided (and reported) by the callee (`OFFER_ANSWER_MARGIN`).
const CALLER_OFFER_MARGIN: Duration = Duration::from_secs(2);

/// Scheduling slack allowed on top of a deadline.
const DEADLINE_SLACK: Duration = Duration::from_millis(1500);

/// `GoodbyeReason::SessionReplaced`.
const SESSION_REPLACED: u32 = 4;

/// The protocol before offer-scoped answers.
const SESSION_2_ALPN: &[u8] = b"telepathy/session/2";

/// A real SEA file, small enough to compare in full.
const RINGTONE: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/sounds/mute.sea"
));

type Harness = ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>;

/// A real caller with an idle session that a scripted callee dialed.
struct ScriptedCallee {
    caller: Harness,
    caller_id: PublicKey,
    caller_states: Arc<Mutex<Vec<CallState>>>,
    callee: Contact,
    endpoint: Endpoint,
    connection: Connection,
    send: ScriptedSend,
    recv: ScriptedRecv,
}

impl ScriptedCallee {
    /// Ends the first session as a callee does whose own dial replaced it.
    async fn lose_session(&mut self) {
        send_scripted_control(
            &mut self.send,
            ScriptedControl::Goodbye {
                reason: SESSION_REPLACED,
            },
        )
        .await;
        // Closing the connection would drop a goodbye that is still on its way.
        let stream = self.send.get_mut();
        stream.finish().unwrap();
        stream.stopped().await.unwrap();
        self.connection.close(0u32.into(), b"session replaced");
    }
}

/// B (the real callee, lower key) has its own dial parked at `Connecting` while the offer
/// of the scripted caller A rings on A's connection. Releasing that dial makes it win the
/// collision, which parks the prompt for the replacement.
struct ScriptedCaller {
    callee: Harness,
    states: Arc<Mutex<Vec<CallState>>>,
    accept_probe: PendingAcceptProbe,
    caller: Contact,
    endpoint: Endpoint,
    offer: ScriptedControl,
    offer_id: u64,
    /// When the callee first received the offer.
    received: Instant,
    _predecessor: Connection,
    _predecessor_send: ScriptedSend,
    predecessor_recv: ScriptedRecv,
}

impl ScriptedCaller {
    async fn new() -> Self {
        let ParkedWinningDial {
            callee,
            states,
            accept_probe,
            caller,
            endpoint,
            connection: predecessor,
            mut send,
            recv,
            ..
        } = ParkedWinningDial::new().await;
        let offer_id = 0x0ff3_5c0d_e000_0001_u64;
        let offer = ScriptedControl::hello(offer_id);
        let received = Instant::now();
        send_scripted_control(&mut send, offer.clone()).await;
        accept_probe.wait_opened().await;
        Self {
            callee,
            states,
            accept_probe,
            caller,
            endpoint,
            offer,
            offer_id,
            received,
            _predecessor: predecessor,
            _predecessor_send: send,
            predecessor_recv: recv,
        }
    }

    /// Lets B's dial land and win, which parks the open prompt, and returns
    /// the winning connection.
    async fn park_prompt_on_winning_dial(&self) -> Connection {
        self.callee.session_status_probe.release_connecting();
        let winner = tokio::time::timeout(Duration::from_secs(5), async {
            self.endpoint.accept().await.unwrap().await.unwrap()
        })
        .await
        .expect("accept the callee's winning dial");
        let peer = self.caller.get_peer_id().to_string();
        wait_for_log_line(
            &["session_stopped_during_accept_prompt", &peer],
            "B's listener session was replaced during the prompt",
        )
        .await;
        wait_for_log_line(
            &["session_cleaned_up", &peer],
            "B's old listener parked the prompt",
        )
        .await;
        winner
    }

    /// The user accepts the prompt while it is parked between two sessions.
    async fn accept_parked_prompt(&self) {
        self.accept_probe.accept();
        self.accept_probe.wait_accepted().await;
        let held = holds_within(
            || slot_state(&self.callee) == CallSlotState::AwaitingRedrive,
            Duration::from_secs(3),
        )
        .await;
        assert!(
            held,
            "the accepted call waits for the caller's next session"
        );
    }

    /// The frontend shows a call from the moment the user accepts, so it must hear
    /// exactly one end when that call can no longer happen.
    fn assert_one_end_heard(&self, waited: bool) {
        let states = call_state_snapshot(&self.states);
        assert!(
            waited && matches!(states.as_slice(), [CallState::CallEnded(..)]),
            "the user accepted the call and must hear one end; slot {:?}, prompts accepted {}, \
             prompts cancelled {}, call states {states:?}",
            slot_state(&self.callee),
            self.accept_probe.accepted.load(Relaxed),
            self.accept_probe.cancelled.load(Relaxed),
        );
    }

    async fn shut_down(self) {
        self.callee.telepathy.shutdown().await;
        self.endpoint.close().await;
    }
}

/// The session under a [`ScriptedCaller`], before the caller offers anything.
struct ParkedWinningDial {
    callee: Harness,
    callee_id: PublicKey,
    states: Arc<Mutex<Vec<CallState>>>,
    accept_probe: PendingAcceptProbe,
    caller: Contact,
    endpoint: Endpoint,
    connection: Connection,
    send: ScriptedSend,
    recv: ScriptedRecv,
}

impl ParkedWinningDial {
    async fn new() -> Self {
        let (key_b, key_a) = ordered_keys();
        Self::parked(key_b, key_a).await
    }

    /// The keys the other way round, so B's parked dial would lose the collision.
    async fn losing() -> Self {
        let (key_a, key_b) = ordered_keys();
        Self::parked(key_b, key_a).await
    }

    async fn parked(key_b: SecretKey, key_a: SecretKey) -> Self {
        let relay_map = shared_relay_map();
        let peer_b = key_b.public();
        let caller = Contact::new("Aleksander Wójcik".into(), key_a.public().to_string()).unwrap();
        let endpoint = bind_scripted_peer(relay_map, key_a).await;
        shared_address_lookup().add_endpoint_info(endpoint.addr());
        let accept_probe = PendingAcceptProbe::default();
        let states = Arc::new(Mutex::new(Vec::new()));
        let callee = build_client_with(
            relay_map,
            key_b,
            vec![caller.clone()],
            &CodecConfig::new(true, true, 5.0),
            mock_host(),
            states.clone(),
            CallbackSpec {
                accept_probe: Some(accept_probe.clone()),
                ..Default::default()
            },
        )
        .await;
        callee.session_status_probe.park_connecting();
        callee.telepathy.start_session(&caller).await;
        callee
            .session_status_probe
            .wait_for(caller.get_peer_id().as_bytes(), SessionStatus::Connecting)
            .await;
        let (connection, send, recv) = open_scripted_session(&endpoint, peer_b).await;
        Self {
            callee,
            callee_id: peer_b,
            states,
            accept_probe,
            caller,
            endpoint,
            connection,
            send,
            recv,
        }
    }
}

/// A real callee with an idle session from a scripted caller. The caller has the higher
/// key, so a second connection from it loses the tiebreaker and parks behind the first.
struct ScriptedCallerSession {
    callee: Harness,
    accept_probe: PendingAcceptProbe,
    caller: Contact,
    callee_peer: PublicKey,
    endpoint: Endpoint,
    predecessor: Connection,
    predecessor_id: uuid::Uuid,
    send: ScriptedSend,
    _recv: ScriptedRecv,
}

impl ScriptedCallerSession {
    async fn new() -> Self {
        let relay_map = shared_relay_map();
        let (key_callee, key_caller) = ordered_keys();
        let callee_peer = key_callee.public();
        let caller =
            Contact::new("Søren Kierkegård".into(), key_caller.public().to_string()).unwrap();
        let accept_probe = PendingAcceptProbe::default();
        let callee = build_client_with_accept_probe(
            relay_map,
            key_callee,
            vec![caller.clone()],
            &CodecConfig::new(true, true, 5.0),
            mock_host(),
            Arc::new(Mutex::new(Vec::new())),
            accept_probe.clone(),
        )
        .await;
        let endpoint = bind_scripted_peer(relay_map, key_caller).await;
        let (predecessor, send, recv) = open_scripted_session(&endpoint, callee_peer).await;
        wait_connected_to(&callee, &caller.get_peer_id()).await;
        let predecessor_id = callee
            .telepathy
            .session_id(&caller.get_peer_id())
            .await
            .expect("the predecessor is published");
        Self {
            callee,
            accept_probe,
            caller,
            callee_peer,
            endpoint,
            predecessor,
            predecessor_id,
            send,
            _recv: recv,
        }
    }

    async fn open_candidate(&self) -> (Connection, ScriptedSend, ScriptedRecv) {
        let candidate = open_scripted_session(&self.endpoint, self.callee_peer).await;
        let peer = self.caller.get_peer_id().to_string();
        wait_for_log_line(
            &[
                "session_collision_deferred_candidate",
                &peer,
                &self.predecessor_id.to_string(),
            ],
            "the reconnection parks behind the live predecessor",
        )
        .await;
        wait_for_log_line(
            &["session_candidate_keepalive_received", &peer],
            "the candidate reaches its deferred read loop",
        )
        .await;
        candidate
    }
}

/// A small generator, so that a seed names one run of a randomized test.
struct Xorshift(u64);

impl Xorshift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

fn mock_host() -> MockAudioHost<MockAudioInput, MockAudioOutput> {
    MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    )
}

/// Two identities with `lower < higher`.
fn ordered_keys() -> (SecretKey, SecretKey) {
    loop {
        let first = SecretKey::generate();
        let second = SecretKey::generate();
        if first.public() < second.public() {
            return (first, second);
        }
    }
}

/// Polls `condition` until it holds or `within` elapses; returns whether it held.
async fn holds_within(mut condition: impl FnMut() -> bool, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        sleep(Duration::from_millis(25)).await;
    }
}

fn call_ended(states: &Arc<Mutex<Vec<CallState>>>) -> Option<(String, bool)> {
    call_state_snapshot(states)
        .into_iter()
        .find_map(|state| match state {
            CallState::CallEnded(message, remote) => Some((message, remote)),
            _ => None,
        })
}

fn slot_state(client: &Harness) -> CallSlotState {
    client.telepathy.call_slot().snapshot().state
}

async fn wait_connected_to(client: &Harness, peer: &PublicKey) {
    client
        .session_status_probe
        .wait_for(
            peer.as_bytes(),
            SessionStatus::Connected {
                relayed: false,
                remote_address: String::new(),
            },
        )
        .await;
}

async fn scripted_callee(caller_name: &str, callee_name: &str) -> ScriptedCallee {
    let relay_map = shared_relay_map();
    let key_caller = SecretKey::generate();
    let key_callee = SecretKey::generate();
    let caller_contact = Contact::new(caller_name.to_string(), key_caller.public().to_string())
        .expect("caller contact");
    let callee = Contact::new(callee_name.to_string(), key_callee.public().to_string())
        .expect("callee contact");
    let caller_states = Arc::new(Mutex::new(Vec::new()));
    let caller = build_client(
        relay_map,
        key_caller,
        vec![callee.clone()],
        &CodecConfig::new(true, true, 5.0),
        mock_host(),
        caller_states.clone(),
    )
    .await;
    let endpoint = bind_scripted_peer(relay_map, key_callee).await;
    let (connection, send, recv) =
        open_scripted_session(&endpoint, caller_contact.get_peer_id()).await;
    wait_connected_to(&caller, &callee.get_peer_id()).await;
    ScriptedCallee {
        caller,
        caller_id: caller_contact.get_peer_id(),
        caller_states,
        callee,
        endpoint,
        connection,
        send,
        recv,
    }
}

/// Reads control messages until the next `Hello` and returns its offer id.
async fn next_offer(recv: &mut ScriptedRecv) -> u64 {
    loop {
        match read_scripted_control(recv).await {
            ScriptedControl::Hello { offer_id, .. } => return offer_id,
            _ => continue,
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_late_answers_for_an_earlier_offer_leave_the_current_offer_ringing() {
    init_test_tracing();
    let mut fixture = scripted_callee("Zoë Castellanos", "Ngozi Adébáyọ̀").await;
    let caller = &fixture.caller;
    let callee_peer = fixture.callee.get_peer_id();

    caller
        .telepathy
        .start_call(&fixture.callee)
        .await
        .expect("the caller places its first offer");
    let first_offer = next_offer(&mut fixture.recv).await;
    caller.telepathy.end_call().await;
    wait_for_slot_idle(caller, &callee_peer.to_string()).await;

    fixture.caller_states.lock().unwrap().clear();
    caller
        .telepathy
        .start_call(&fixture.callee)
        .await
        .expect("the caller places its second offer");
    let second_offer = next_offer(&mut fixture.recv).await;
    assert_ne!(
        second_offer, first_offer,
        "precondition: a new call is a new offer"
    );
    assert_eq!(slot_state(caller), CallSlotState::PendingOutgoing);

    // The callee's answers to the first offer arrive only now.
    for late in [
        ScriptedControl::Reject {
            offer_id: first_offer,
            reason: ScriptedRejectReason::Declined,
        },
        ScriptedControl::Busy {
            offer_id: first_offer,
        },
        ScriptedControl::hello_ack(first_offer),
    ] {
        send_scripted_control(&mut fixture.send, late).await;
    }
    let disturbed = holds_within(
        || {
            slot_state(caller) != CallSlotState::PendingOutgoing
                || !call_state_snapshot(&fixture.caller_states).is_empty()
        },
        Duration::from_millis(1500),
    )
    .await;
    let disturbed_states = call_state_snapshot(&fixture.caller_states);
    let disturbed_slot = slot_state(caller);
    // The caller withdrew the first offer, so nobody is in a call that it would have to end.
    let said = read_scripted_control_within(&mut fixture.recv, Duration::from_millis(100)).await;

    // The answer to the live offer still ends it.
    send_scripted_control(
        &mut fixture.send,
        ScriptedControl::Reject {
            offer_id: second_offer,
            reason: ScriptedRejectReason::Declined,
        },
    )
    .await;
    let ended = holds_within(
        || call_ended(&fixture.caller_states).is_some(),
        Duration::from_secs(5),
    )
    .await;
    let final_states = call_state_snapshot(&fixture.caller_states);

    if !ended {
        caller.telepathy.end_call().await;
    }
    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert!(
        !disturbed,
        "late answers for offer {first_offer:#x} changed the caller's live offer \
         {second_offer:#x}: slot {disturbed_slot:?}, call states {disturbed_states:?}"
    );
    assert_eq!(said, None, "the caller answered a late answer");
    assert!(ended, "the Reject for the live offer must end it");
    let declined = format!("{} did not accept the call", fixture.callee.nickname());
    assert!(
        matches!(
            final_states.as_slice(),
            [CallState::CallEnded(message, true)] if *message == declined
        ),
        "the live offer ends once, as declined; call states {final_states:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_caller_hang_up_withdraws_its_offer_by_id() {
    init_test_tracing();
    let mut fixture = scripted_callee("Ingrid Þórsdóttir", "Mateus São João").await;
    let caller = &fixture.caller;

    caller
        .telepathy
        .start_call(&fixture.callee)
        .await
        .expect("the caller places an offer");
    let offer = next_offer(&mut fixture.recv).await;
    caller.telepathy.end_call().await;
    let withdrawal = read_scripted_control(&mut fixture.recv).await;
    wait_for_slot_idle(caller, &fixture.callee.get_peer_id().to_string()).await;

    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert_eq!(
        withdrawal,
        ScriptedControl::Withdraw { offer_id: offer },
        "hanging up on an unanswered offer must withdraw that offer"
    );
}

/// B's second connection parks as a deferred candidate behind its silent first one. When
/// the first one closes, the candidate is promoted and A re-drives the same offer on it.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_redriven_offer_keeps_the_callers_first_deadline() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let (key_a, key_b) = ordered_keys();
    let contact_a = Contact::new("Amaru Quispe".to_string(), key_a.public().to_string()).unwrap();
    let contact_b =
        Contact::new("Beatriz Gonçalves".to_string(), key_b.public().to_string()).unwrap();
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let states_a = Arc::new(Mutex::new(Vec::new()));
    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &CodecConfig::new(true, true, 5.0),
        mock_host(),
        states_a.clone(),
    )
    .await;
    let endpoint_b = bind_scripted_peer(relay_map, key_b).await;
    let (predecessor, _predecessor_send, mut predecessor_recv) =
        open_scripted_session(&endpoint_b, peer_a).await;
    wait_connected_to(&client_a, &peer_b).await;
    let predecessor_id = client_a.telepathy.session_id(&peer_b).await.unwrap();

    let started = Instant::now();
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("A places the offer");
    let offer = next_offer(&mut predecessor_recv).await;

    let (_candidate, _candidate_send, mut candidate_recv) =
        open_scripted_session(&endpoint_b, peer_a).await;
    wait_for_log_line(
        &[
            "session_collision_deferred_candidate",
            &predecessor_id.to_string(),
        ],
        "B's reconnection parks behind the predecessor",
    )
    .await;
    sleep(Duration::from_secs(5).saturating_sub(started.elapsed())).await;
    predecessor.close(0u32.into(), b"predecessor path lost");
    wait_for_log_line(
        &[
            "session_collision_candidate_promoted",
            &predecessor_id.to_string(),
        ],
        "the candidate takes over the session",
    )
    .await;
    let redriven = next_offer(&mut candidate_recv).await;
    let redriven_at = started.elapsed();
    assert_eq!(redriven, offer, "a re-drive keeps the offer id");

    let caller_window = CALLEE_OFFER_WINDOW + CALLER_OFFER_MARGIN;
    holds_within(
        || call_ended(&states_a).is_some(),
        caller_window + Duration::from_secs(10),
    )
    .await;
    let ended_at = started.elapsed();
    let ended = call_ended(&states_a);
    let withdrawal =
        read_scripted_control_within(&mut candidate_recv, Duration::from_secs(2)).await;

    if ended.is_none() {
        client_a.telepathy.end_call().await;
    }
    client_a.telepathy.shutdown().await;
    endpoint_b.close().await;

    assert_eq!(
        ended,
        Some((
            format!("{} did not respond to the call", contact_b.nickname()),
            true
        )),
        "the unanswered offer ends as not answered"
    );
    assert!(
        ended_at >= caller_window && ended_at <= caller_window + DEADLINE_SLACK,
        "the caller's deadline must run from its first Hello ({caller_window:?} after it), \
         not from the re-drive at {redriven_at:?}; the offer ended at {ended_at:?}"
    );
    assert_eq!(
        withdrawal,
        Some(ScriptedControl::Withdraw { offer_id: offer }),
        "a caller that gives up withdraws the offer on the session that carries it"
    );
}

/// The callee announces that its own dial replaced the session, but the new connection
/// takes longer to arrive than any short grace.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_caller_keeps_its_offer_until_a_slow_replacement_arrives() {
    init_test_tracing();
    let mut callee = scripted_callee("Alicja Wiśniewska", "Bartholomew O'Neill").await;
    let caller_id = callee.caller_id;
    callee
        .caller
        .telepathy
        .start_call(&callee.callee)
        .await
        .expect("the caller places the offer");
    let offer = next_offer(&mut callee.recv).await;

    callee.lose_session().await;
    sleep(Duration::from_secs(2)).await;
    let early_end = call_ended(&callee.caller_states);
    let (_replacement, mut send, mut recv) =
        open_scripted_session(&callee.endpoint, caller_id).await;

    assert_eq!(early_end, None, "the caller gave up on an offer in time");
    assert_eq!(next_offer(&mut recv).await, offer, "the same offer returns");
    send_scripted_control(&mut send, ScriptedControl::hello_ack(offer)).await;
    wait_for_connected(&callee.caller_states, "the re-driven call").await;

    callee.caller.telepathy.end_call().await;
    callee.caller.telepathy.shutdown().await;
    callee.endpoint.close().await;
}

/// A callee whose session stopped may be on its way back on another one, so the caller
/// keeps its offer for half a second before it tells the user.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_caller_gives_a_callee_whose_session_stopped_half_a_second() {
    /// `PENDING_OUTGOING_REPLACEMENT_GRACE` in `session/negotiation/mod.rs`.
    const REPLACEMENT_GRACE: Duration = Duration::from_millis(500);
    /// `GoodbyeReason::SessionStopped`.
    const SESSION_STOPPED: u32 = 0;
    init_test_tracing();
    let mut fixture = scripted_callee("Mirela Popescu", "Oluwaseun Adéyẹmí").await;
    let caller = &fixture.caller;
    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    next_offer(&mut fixture.recv).await;

    let stopped = Instant::now();
    let goodbye = ScriptedControl::Goodbye {
        reason: SESSION_STOPPED,
    };
    send_scripted_control(&mut fixture.send, goodbye).await;
    let ended = || call_ended(&fixture.caller_states).is_some();
    assert!(holds_within(ended, Duration::from_secs(5)).await);
    let waited = stopped.elapsed();
    let end = call_ended(&fixture.caller_states);
    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    let session_stopped = format!(
        "{} did not accept the call because the session was stopped",
        fixture.callee.nickname()
    );
    assert_eq!(end, Some((session_stopped, true)));
    assert!(
        waited >= REPLACEMENT_GRACE,
        "the offer ended after {waited:?}"
    );
}

/// The callee's prompt is parked for the replacement, so the withdrawal must be the first
/// thing said on it. The caller is free at once, here to join a room with the same peer.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_hang_up_between_sessions_is_withdrawn_on_the_replacement() {
    init_test_tracing();
    let mut callee = scripted_callee("Ingrid Sørensen", "Tomás Ortega").await;
    let caller_id = callee.caller_id;
    callee
        .caller
        .telepathy
        .start_call(&callee.callee)
        .await
        .expect("the caller places the offer");
    let offer = next_offer(&mut callee.recv).await;
    callee.lose_session().await;

    callee.caller.telepathy.end_call().await;
    let mut members = vec![caller_id.to_string(), callee.callee.peer_id()];
    members.sort();
    callee
        .caller
        .telepathy
        .join_room(members)
        .await
        .expect("the hang-up frees the caller for a room at once");
    let (_replacement, _send, mut recv) = open_scripted_session(&callee.endpoint, caller_id).await;

    assert_eq!(
        read_scripted_control(&mut recv).await,
        ScriptedControl::Withdraw { offer_id: offer }
    );
    callee.caller.telepathy.end_call().await;
    callee.caller.telepathy.shutdown().await;
    callee.endpoint.close().await;
}

/// Each round hangs up a little later: before the replacement starts, before it sends the
/// offer again, or after.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_hang_up_while_the_replacement_takes_over_is_always_withdrawn() {
    const ROUNDS: u32 = 40;
    init_test_tracing();
    let mut callee = scripted_callee("Ingrid Sørensen", "Tomás Ortega").await;
    let callee_id = callee.callee.get_peer_id();
    let mut unheard = Vec::new();
    for round in 0..ROUNDS {
        let caller = &callee.caller.telepathy;
        caller.start_call(&callee.callee).await.unwrap();
        let offer = next_offer(&mut callee.recv).await;
        let replaced = caller.session_id(&callee_id).await;
        callee.lose_session().await;

        let after_takeover = Duration::from_micros(50) * round;
        let caller = &callee.caller.telepathy;
        let hang_up = async {
            loop {
                let current = caller.session_id(&callee_id).await;
                if current.is_some() && current != replaced {
                    break;
                }
                tokio::task::yield_now().await;
            }
            sleep(after_takeover).await;
            caller.end_call().await;
        };
        let ((connection, send, recv), ()) = tokio::join!(
            open_scripted_session(&callee.endpoint, callee.caller_id),
            hang_up
        );
        (callee.connection, callee.send, callee.recv) = (connection, send, recv);

        let withdrawal = ScriptedControl::Withdraw { offer_id: offer };
        let heard = tokio::time::timeout(Duration::from_secs(2), async {
            while read_scripted_control(&mut callee.recv).await != withdrawal {}
        })
        .await;
        if heard.is_err() {
            unheard.push(after_takeover);
        }
    }
    callee.caller.telepathy.shutdown().await;
    callee.endpoint.close().await;
    assert!(
        unheard.is_empty(),
        "the callee keeps ringing after hang-ups this long after the takeover: {unheard:?}"
    );
}

/// The callee's own dial is still connecting, but it would lose the collision and never
/// replace this session. The answer does not wait for it.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_an_answer_is_not_held_for_a_dial_that_would_lose() {
    init_test_tracing();
    let ParkedWinningDial {
        callee,
        accept_probe,
        endpoint,
        connection: _connection,
        mut send,
        mut recv,
        ..
    } = ParkedWinningDial::losing().await;
    let offer_id = 0x0ff3_5c0d_e000_0003;
    send_scripted_control(&mut send, ScriptedControl::hello(offer_id)).await;
    accept_probe.wait_opened().await;

    accept_probe.accept();
    // A held answer waits five seconds for the dial.
    let answer = read_scripted_control_within(&mut recv, Duration::from_secs(2)).await;
    callee.session_status_probe.release_connecting();
    callee.telepathy.shutdown().await;
    endpoint.close().await;

    assert_eq!(answer, Some(ScriptedControl::hello_ack(offer_id)));
}

/// The peer answers the user's call while a dial of the app's own is about to replace the
/// session, so the app holds the answer. The user hangs up meanwhile. The peer is in the
/// call and has to hear that, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_while_the_answer_is_held_for_the_apps_dial_tells_the_peer() {
    /// `GoodbyeReason::None`.
    const HUNG_UP: u32 = 3;
    init_test_tracing();
    let ParkedWinningDial {
        callee: app,
        states,
        caller: peer,
        endpoint,
        connection: _connection,
        mut send,
        mut recv,
        ..
    } = ParkedWinningDial::new().await;
    app.telepathy.start_call(&peer).await.unwrap();
    let offer_id = next_offer(&mut recv).await;
    send_scripted_control(&mut send, ScriptedControl::hello_ack(offer_id)).await;
    wait_for_log_line(
        &[
            "hello_ack_held_for_winning_dial",
            &peer.get_peer_id().to_string(),
        ],
        "the app holds the answer",
    )
    .await;

    app.telepathy.end_call().await;

    let said = read_scripted_control(&mut recv).await;
    // A withdrawal that the app still owed the peer would come ahead of the next offer.
    app.telepathy.start_call(&peer).await.unwrap();
    let next = read_scripted_control(&mut recv).await;
    let connected = call_state_snapshot(&states)
        .iter()
        .any(|state| matches!(state, CallState::Connected));
    app.session_status_probe.release_connecting();
    app.telepathy.shutdown().await;
    endpoint.close().await;

    assert_eq!(said, ScriptedControl::Goodbye { reason: HUNG_UP });
    assert!(
        matches!(next, ScriptedControl::Hello { offer_id: later, .. } if later != offer_id),
        "the app says nothing more of the call the user left: {next:?}"
    );
    assert!(!connected, "the call the user left never starts");
}

/// Everything the app still says on a session it ends, without the keepalives.
async fn last_words(recv: &mut ScriptedRecv) -> Vec<ScriptedControl> {
    let reading = async {
        let mut said = Vec::new();
        while let Some(Ok(frame)) = recv.next().await {
            let message = ScriptedControl::read_from_buffer(&frame[..]).expect("a control message");
            if message != ScriptedControl::KeepAlive {
                said.push(message);
            }
        }
        said
    };
    tokio::time::timeout(Duration::from_secs(5), reading)
        .await
        .expect("the app ends its session")
}

/// The peer answered and is in the call while the app holds the answer for its own dial.
/// The user then blocks the peer or removes the contact, which ends the call and the
/// session together. A goodbye for a stopped session would keep the peer waiting for the
/// call to come again. Returns the end of the call that the user heard.
async fn the_end_of_a_peer_whose_answer_is_held_hangs_up_on_it(
    block: bool,
) -> Option<(String, bool)> {
    /// `GoodbyeReason::None`.
    const HUNG_UP: u32 = 3;
    init_test_tracing();
    let ParkedWinningDial {
        callee: app,
        states,
        caller: peer,
        endpoint,
        connection: _connection,
        mut send,
        mut recv,
        ..
    } = ParkedWinningDial::new().await;
    app.telepathy.start_call(&peer).await.unwrap();
    let offer_id = next_offer(&mut recv).await;
    send_scripted_control(&mut send, ScriptedControl::hello_ack(offer_id)).await;
    wait_for_log_line(
        &[
            "hello_ack_held_for_winning_dial",
            &peer.get_peer_id().to_string(),
        ],
        "the app holds the answer",
    )
    .await;

    if block {
        app.telepathy.block_peer(peer.get_peer_id()).await;
    } else {
        app.telepathy.stop_session(&peer).await;
    }

    let said = last_words(&mut recv).await;
    let end = call_ended(&states);
    app.session_status_probe.release_connecting();
    app.telepathy.shutdown().await;
    endpoint.close().await;

    assert_eq!(said, [ScriptedControl::Goodbye { reason: HUNG_UP }]);
    end
}

#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_24_blocking_a_peer_whose_answer_is_held_hangs_up_on_it() {
    let end = the_end_of_a_peer_whose_answer_is_held_hangs_up_on_it(true).await;
    assert_eq!(end, None, "a block ends the call without an event");
}

#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_24_removing_a_contact_whose_answer_is_held_hangs_up_on_it() {
    the_end_of_a_peer_whose_answer_is_held_hangs_up_on_it(false).await;
}

/// The user accepted the peer's offer, and the app holds its answer for its own dial when
/// the user blocks the peer. The caller hears that its offer is declined, as after a
/// hang-up.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_24_blocking_a_caller_whose_answer_is_held_declines_its_offer() {
    init_test_tracing();
    let ParkedWinningDial {
        callee: app,
        accept_probe,
        caller: peer,
        endpoint,
        connection: _connection,
        mut send,
        mut recv,
        ..
    } = ParkedWinningDial::new().await;
    let offer_id = 0x0ff3_5c0d_e000_0024;
    send_scripted_control(&mut send, ScriptedControl::hello(offer_id)).await;
    accept_probe.wait_opened().await;
    accept_probe.accept();
    wait_for_log_line(
        &[
            "hello_ack_held_for_winning_dial",
            &peer.get_peer_id().to_string(),
        ],
        "the app holds its answer",
    )
    .await;

    app.telepathy.block_peer(peer.get_peer_id()).await;

    let said = last_words(&mut recv).await;
    app.session_status_probe.release_connecting();
    app.telepathy.shutdown().await;
    endpoint.close().await;

    let declined = ScriptedControl::Reject {
        offer_id,
        reason: ScriptedRejectReason::Declined,
    };
    assert_eq!(said, [declined]);
}

/// The block and the peer's answer cross. The app reads the answer before the block, after
/// it or never, and the peer is in the call from its answer on. So it has to hear the end
/// every time: the offer withdrawn, or a hang-up. Each round blocks another contact a
/// little later after its answer.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_24_a_block_that_crosses_the_peers_answer_ends_the_peers_call() {
    /// `GoodbyeReason::None`.
    const HUNG_UP: u32 = 3;
    init_test_tracing();
    let relay_map = shared_relay_map();
    let app_key = SecretKey::generate();
    let app_id = app_key.public();
    let app = build_client(
        relay_map,
        app_key,
        Vec::new(),
        &CodecConfig::new(true, true, 5.0),
        mock_host(),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    let mut left_in_the_call = Vec::new();
    for round in 0..24 {
        let peer_key = SecretKey::generate();
        let peer_id = peer_key.public();
        let peer = Contact::new(format!("Ngozi Adeyemi {round}"), peer_id.to_string()).unwrap();
        app.telepathy.update_contact(&peer);
        let endpoint = bind_scripted_peer(relay_map, peer_key).await;
        let (_connection, mut send, mut recv) = open_scripted_session(&endpoint, app_id).await;
        tokio::time::timeout(Duration::from_secs(5), async {
            while app.telepathy.session_id(&peer_id).await.is_none() {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the app admits its contact's session");
        app.telepathy.start_call(&peer).await.unwrap();
        let offer_id = next_offer(&mut recv).await;
        send_scripted_control(&mut send, ScriptedControl::hello_ack(offer_id)).await;
        // The answer takes a few hundred microseconds to arrive, less than a timer measures.
        let block_at = std::time::Instant::now() + Duration::from_micros(40 * round);
        while std::time::Instant::now() < block_at {
            std::hint::spin_loop();
        }

        app.telepathy.block_peer(peer_id).await;

        let said = last_words(&mut recv).await;
        let withdrawn = [ScriptedControl::Withdraw { offer_id }];
        let hung_up = [ScriptedControl::Goodbye { reason: HUNG_UP }];
        if said != withdrawn && said != hung_up {
            left_in_the_call.push((round, said));
        }
        endpoint.close().await;
    }
    app.telepathy.shutdown().await;

    assert!(
        left_in_the_call.is_empty(),
        "rounds in which the peer did not hear the end of its call: {left_in_the_call:?}"
    );
}

/// The callee's dial replaces the session that carries the user's offer, and the app sends
/// the offer again on the new one. The call goes on, so the replaced session must not
/// withdraw the offer, which would close the callee's prompt for good.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_24_an_offer_on_a_session_the_callees_dial_replaced_is_not_withdrawn() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    // The dial of the lower key wins, so the peer's second connection replaces its first.
    let (peer_key, app_key) = ordered_keys();
    let app_id = app_key.public();
    let peer = Contact::new("Whetu Tāwhiri".into(), peer_key.public().to_string()).unwrap();
    let app = build_client(
        relay_map,
        app_key,
        vec![peer.clone()],
        &CodecConfig::new(true, true, 5.0),
        mock_host(),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    let endpoint = bind_scripted_peer(relay_map, peer_key).await;
    let (_replaced, _replaced_send, mut replaced_recv) =
        open_scripted_session(&endpoint, app_id).await;
    wait_connected_to(&app, &peer.get_peer_id()).await;
    app.telepathy.start_call(&peer).await.unwrap();
    let offer_id = next_offer(&mut replaced_recv).await;

    let (_winner, _winner_send, mut winner_recv) = open_scripted_session(&endpoint, app_id).await;

    let said_on_the_replaced_session = last_words(&mut replaced_recv).await;
    let offered_again = next_offer(&mut winner_recv).await;
    app.telepathy.end_call().await;
    app.telepathy.shutdown().await;
    endpoint.close().await;

    assert_eq!(said_on_the_replaced_session, []);
    assert_eq!(offered_again, offer_id);
}

/// The user hangs up while the app holds the peer's answer, and the peer, which is in the
/// call, hangs up in the same moment. Its goodbye arrives during the user's next call.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_24_a_goodbye_that_crosses_the_hang_up_on_a_held_answer_leaves_the_next_call() {
    /// `GoodbyeReason::None`.
    const HUNG_UP: u32 = 3;
    init_test_tracing();
    let ParkedWinningDial {
        callee: app,
        states,
        caller: peer,
        endpoint,
        connection: _connection,
        mut send,
        mut recv,
        ..
    } = ParkedWinningDial::new().await;
    let held = [
        "hello_ack_held_for_winning_dial",
        &peer.get_peer_id().to_string(),
    ];
    app.telepathy.start_call(&peer).await.unwrap();
    let offer_id = next_offer(&mut recv).await;
    send_scripted_control(&mut send, ScriptedControl::hello_ack(offer_id)).await;
    wait_for_log_line(&held, "the app holds the answer").await;
    app.telepathy.end_call().await;

    app.telepathy.start_call(&peer).await.unwrap();
    let next_offer_id = next_offer(&mut recv).await;
    send_scripted_control(&mut send, ScriptedControl::Goodbye { reason: HUNG_UP }).await;
    send_scripted_control(&mut send, ScriptedControl::hello_ack(next_offer_id)).await;

    // The app holds this answer too, which shows that it read it as one.
    let answered = holds_within(
        || log_lines_containing(&held).len() == 2,
        Duration::from_secs(5),
    )
    .await;
    let end = call_ended(&states);
    app.session_status_probe.release_connecting();
    app.telepathy.shutdown().await;
    endpoint.close().await;

    assert!(
        answered,
        "the goodbye for the call the user left ended the next one: {end:?}"
    );
}

/// A dial of the app's own replaces the session that carries the user's offer. The callee
/// hears that the offer comes again. With `answered` it has accepted the offer by then,
/// and the app holds that answer for its dial.
async fn an_offer_on_a_session_the_callers_dial_replaced_says_so(answered: bool) {
    init_test_tracing();
    let ParkedWinningDial {
        callee: app,
        caller: peer,
        endpoint,
        connection: _replaced,
        mut send,
        mut recv,
        ..
    } = ParkedWinningDial::new().await;
    app.telepathy.start_call(&peer).await.unwrap();
    let offer = next_offer(&mut recv).await;
    if answered {
        send_scripted_control(&mut send, ScriptedControl::hello_ack(offer)).await;
        wait_for_log_line(
            &[
                "hello_ack_held_for_winning_dial",
                &peer.get_peer_id().to_string(),
            ],
            "the app holds the answer",
        )
        .await;
    }

    app.session_status_probe.release_connecting();
    let winner = tokio::time::timeout(Duration::from_secs(5), async {
        endpoint.accept().await.unwrap().await.unwrap()
    })
    .await
    .expect("accept the app's winning dial");
    let said_on_the_replaced_session = read_scripted_control(&mut recv).await;
    let (_winner_send, mut winner_recv) = accept_scripted_stream(&winner).await;
    let offered_again = next_offer(&mut winner_recv).await;
    app.telepathy.end_call().await;
    app.telepathy.shutdown().await;
    endpoint.close().await;

    let replaced = ScriptedControl::Goodbye {
        reason: SESSION_REPLACED,
    };
    assert_eq!(said_on_the_replaced_session, replaced);
    assert_eq!(offered_again, offer);
}

/// The callee keeps its prompt until the offer comes again.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_an_offer_on_a_session_the_callers_dial_replaced_says_so() {
    an_offer_on_a_session_the_callers_dial_replaced_says_so(false).await;
}

/// The callee is in the call, and keeps it for the offer that comes again.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_an_answer_held_on_a_session_the_callers_dial_replaced_says_so() {
    an_offer_on_a_session_the_callers_dial_replaced_says_so(true).await;
}

/// No app answers an offer with a plain goodbye, and one that did not cross a hang-up of
/// the user is not left over from an earlier call either. It ends the offer.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_a_goodbye_that_crossed_nothing_ends_the_offer() {
    /// `GoodbyeReason::None`.
    const HUNG_UP: u32 = 3;
    init_test_tracing();
    let mut fixture = scripted_callee("Þórdís Björnsdóttir", "Rangi Parata").await;
    let caller = &fixture.caller;
    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    next_offer(&mut fixture.recv).await;

    send_scripted_control(
        &mut fixture.send,
        ScriptedControl::Goodbye { reason: HUNG_UP },
    )
    .await;
    let ended = || call_ended(&fixture.caller_states).is_some();
    let ended_at_once = holds_within(ended, Duration::from_secs(5)).await;
    let end = call_ended(&fixture.caller_states);
    caller.telepathy.end_call().await;
    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert!(
        ended_at_once,
        "the offer waits on after the callee's goodbye"
    );
    let not_accepted = format!("{} did not accept the call", fixture.callee.nickname());
    assert_eq!(end, Some((not_accepted, true)));
}

/// The callee's own dial replaces the session while the caller's offer rings. The caller
/// hears on the old session that its offer has to come again.
#[tokio::test(flavor = "multi_thread")]
async fn sess_01_a_prompt_parked_by_the_callees_dial_tells_the_caller() {
    init_test_tracing();
    let mut fixture = ScriptedCaller::new().await;
    let _winner = fixture.park_prompt_on_winning_dial().await;

    let said = read_scripted_control(&mut fixture.predecessor_recv).await;

    let replaced = ScriptedControl::Goodbye {
        reason: SESSION_REPLACED,
    };
    assert_eq!(said, replaced);
    fixture.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sess_01_control_a_redrive_answers_a_prompt_accepted_while_parked() {
    init_test_tracing();
    let fixture = ScriptedCaller::new().await;
    let winner = fixture.park_prompt_on_winning_dial().await;
    let (mut send, mut recv) = accept_scripted_stream(&winner).await;
    fixture.accept_parked_prompt().await;

    send_scripted_control(&mut send, fixture.offer.clone()).await;

    assert_eq!(
        read_scripted_control(&mut recv).await,
        ScriptedControl::hello_ack(fixture.offer_id)
    );
    assert_eq!(fixture.accept_probe.opened.load(Relaxed), 1);
    fixture.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sess_01_a_prompt_accepted_while_parked_ends_when_no_offer_follows() {
    init_test_tracing();
    let fixture = ScriptedCaller::new().await;
    let _winner = fixture.park_prompt_on_winning_dial().await;
    fixture.accept_parked_prompt().await;
    let accepted_at = Instant::now();

    let heard = holds_within(
        || call_ended(&fixture.states).is_some(),
        CALLEE_OFFER_WINDOW + DEADLINE_SLACK,
    )
    .await;
    println!(
        "PROBE sess_01 no Hello: {:?} after the accept: slot {:?}, states {:?}",
        accepted_at.elapsed(),
        slot_state(&fixture.callee),
        call_state_snapshot(&fixture.states)
    );

    fixture.assert_one_end_heard(heard);
    fixture.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sess_01_a_prompt_accepted_while_parked_ends_when_the_caller_withdraws() {
    init_test_tracing();
    let fixture = ScriptedCaller::new().await;
    let winner = fixture.park_prompt_on_winning_dial().await;
    let (mut send, _recv) = accept_scripted_stream(&winner).await;
    fixture.accept_parked_prompt().await;

    send_scripted_control(
        &mut send,
        ScriptedControl::Withdraw {
            offer_id: fixture.offer_id,
        },
    )
    .await;
    wait_for_slot_idle(&fixture.callee, "the withdrawal releases the slot").await;

    let heard = holds_within(
        || call_ended(&fixture.states).is_some(),
        Duration::from_secs(3),
    )
    .await;
    fixture.assert_one_end_heard(heard);
    fixture.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sess_01_a_hang_up_after_accepting_a_parked_prompt_frees_the_slot() {
    init_test_tracing();
    let fixture = ScriptedCaller::new().await;
    let _winner = fixture.park_prompt_on_winning_dial().await;
    fixture.accept_parked_prompt().await;

    let started = Instant::now();
    fixture.callee.telepathy.end_call().await;
    let took = started.elapsed();
    let slot = slot_state(&fixture.callee);
    let next_call = fixture.callee.telepathy.start_call(&fixture.caller).await;
    println!("PROBE sess_01 hang-up: end_call {took:?}, slot {slot:?}, next call {next_call:?}");

    assert_eq!(
        slot,
        CallSlotState::Idle,
        "the slot must be free when end_call returns; it took {took:?} and the next call \
         returned {next_call:?}"
    );
    assert!(
        took < Duration::from_secs(2),
        "end_call ran into its fallback timeout: {took:?}"
    );
    fixture.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_transferred_prompt_keeps_the_callees_first_deadline() {
    init_test_tracing();
    let fixture = ScriptedCaller::new().await;
    sleep(Duration::from_secs(4).saturating_sub(fixture.received.elapsed())).await;
    let winner = fixture.park_prompt_on_winning_dial().await;
    let (mut send, mut recv) = accept_scripted_stream(&winner).await;
    send_scripted_control(&mut send, fixture.offer.clone()).await;
    wait_for_log_line(
        &[
            "accept_prompt_transferred",
            &fixture.caller.get_peer_id().to_string(),
        ],
        "the winning session adopts the open prompt",
    )
    .await;
    let adopted_at = fixture.received.elapsed();

    let closed = holds_within(
        || fixture.accept_probe.cancelled.load(Relaxed) > 0,
        CALLEE_OFFER_WINDOW + Duration::from_secs(10),
    )
    .await;
    let closed_at = fixture.received.elapsed();
    let answer = read_scripted_control_within(&mut recv, Duration::from_secs(3)).await;
    wait_for_slot_idle(&fixture.callee, "the expired prompt releases its slot").await;

    fixture.callee.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert!(closed, "the adopted prompt must expire");
    assert!(
        closed_at <= CALLEE_OFFER_WINDOW + DEADLINE_SLACK,
        "the prompt must close {CALLEE_OFFER_WINDOW:?} after the offer first arrived, \
         not {CALLEE_OFFER_WINDOW:?} after its adoption at {adopted_at:?}; it closed at \
         {closed_at:?}"
    );
    assert_eq!(fixture.accept_probe.opened.load(Relaxed), 1);
    assert_eq!(fixture.accept_probe.accepted.load(Relaxed), 0);
    assert_eq!(
        answer,
        Some(ScriptedControl::Reject {
            offer_id: fixture.offer_id,
            reason: ScriptedRejectReason::Unanswered,
        }),
        "an expired prompt tells the caller its offer went unanswered"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_parked_prompt_expires_at_the_offers_first_deadline() {
    init_test_tracing();
    let fixture = ScriptedCaller::new().await;
    sleep(Duration::from_secs(4).saturating_sub(fixture.received.elapsed())).await;
    let _winner = fixture.park_prompt_on_winning_dial().await;
    let parked_at = fixture.received.elapsed();

    let closed = holds_within(
        || fixture.accept_probe.cancelled.load(Relaxed) > 0,
        CALLEE_OFFER_WINDOW + Duration::from_secs(10),
    )
    .await;
    let closed_at = fixture.received.elapsed();
    wait_for_log_line(
        &[
            "parked_accept_transfer_expired",
            &fixture.caller.get_peer_id().to_string(),
        ],
        "the parked prompt closes by expiry",
    )
    .await;
    wait_for_slot_idle(
        &fixture.callee,
        "the expired parked prompt releases its slot",
    )
    .await;

    fixture.callee.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert!(closed, "the parked prompt must expire");
    assert!(
        closed_at <= CALLEE_OFFER_WINDOW + DEADLINE_SLACK,
        "the parked prompt must close {CALLEE_OFFER_WINDOW:?} after the offer first arrived, \
         not {CALLEE_OFFER_WINDOW:?} after it parked at {parked_at:?}; it closed at {closed_at:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_withdrawn_offer_buffered_on_a_candidate_never_prompts() {
    withdrawn_offer_buffered_on_a_candidate(0).await;
}

/// The same when the caller then withdraws more offers than the callee remembers, so only
/// the candidate still knows that the offer it buffered is withdrawn.
#[tokio::test(flavor = "multi_thread")]
async fn a_withdrawn_offer_buffered_on_a_candidate_never_prompts_once_it_is_forgotten() {
    /// `INCOMING_OFFERS_PER_PEER` in `directory/continuity.rs`.
    const OFFERS_REMEMBERED: u64 = 16;
    withdrawn_offer_buffered_on_a_candidate(OFFERS_REMEMBERED).await;
}

async fn withdrawn_offer_buffered_on_a_candidate(later_withdrawals: u64) {
    init_test_tracing();
    let fixture = ScriptedCallerSession::new().await;
    let peer = fixture.caller.get_peer_id().to_string();
    let (candidate, mut candidate_send, _candidate_recv) = fixture.open_candidate().await;

    let offer_id = 0xa11c_e5ca_11ed_0001;
    send_scripted_control(&mut candidate_send, ScriptedControl::hello(offer_id)).await;
    wait_for_log_line(
        &["session_candidate_message_buffered", &peer],
        "the offer is buffered on the parked candidate",
    )
    .await;
    // A keep-alive between the offer and its withdrawal does not end the reading ahead.
    send_scripted_control(&mut candidate_send, ScriptedControl::KeepAlive).await;
    for later in 0..=later_withdrawals {
        let offer_id = offer_id + later;
        send_scripted_control(&mut candidate_send, ScriptedControl::Withdraw { offer_id }).await;
    }
    let last = (offer_id + later_withdrawals).to_string();
    wait_for_log_line(
        &["session_candidate_offer_withdrawn", &peer, &last],
        "the parked candidate reads the withdrawals queued behind the offer",
    )
    .await;

    fixture
        .predecessor
        .close(0u32.into(), b"predecessor path lost");
    wait_for_log_line(
        &[
            "session_collision_candidate_promoted",
            &fixture.predecessor_id.to_string(),
        ],
        "the candidate takes over",
    )
    .await;
    let prompted = holds_within(
        || fixture.accept_probe.opened.load(Relaxed) > 0,
        Duration::from_secs(3),
    )
    .await;
    let slot = slot_state(&fixture.callee);

    fixture.callee.telepathy.shutdown().await;
    candidate.close(0u32.into(), b"test done");
    fixture.endpoint.close().await;

    assert!(
        !prompted,
        "a promoted candidate prompted for offer {offer_id:#x}, which the caller had withdrawn"
    );
    assert_eq!(slot, CallSlotState::Idle);
}

/// The wait can outlast the callee's record of the offer, so the promoted candidate must
/// not take the offer for a new one with a new window.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_offer_that_expired_while_buffered_never_prompts() {
    init_test_tracing();
    let mut fixture = ScriptedCallerSession::new().await;
    let peer = fixture.caller.get_peer_id().to_string();
    let probe = fixture.accept_probe.clone();
    let (candidate, mut candidate_send, mut candidate_recv) = fixture.open_candidate().await;

    let buffered_offer = 0xb0ff_e2ed_0000_0001;
    send_scripted_control(&mut candidate_send, ScriptedControl::hello(buffered_offer)).await;
    wait_for_log_line(
        &["session_candidate_message_buffered", &peer],
        "the offer is buffered on the parked candidate",
    )
    .await;
    let buffered_at = Instant::now();

    // Sixteen later offers push the buffered one out of the callee's record
    // (`INCOMING_OFFERS_PER_PEER`). Only the last of these withdrawals has a `Hello` before
    // it, so its log line shows that the callee handled them all.
    let last_offer = 0xb0ff_e2ed_0000_0011;
    for later_offer in 0xb0ff_e2ed_0000_0002..=last_offer {
        if later_offer == last_offer {
            send_scripted_control(&mut fixture.send, ScriptedControl::hello(later_offer)).await;
        }
        send_scripted_control(
            &mut fixture.send,
            ScriptedControl::Withdraw {
                offer_id: later_offer,
            },
        )
        .await;
    }
    assert!(
        holds_within(|| log_settled(&peer, last_offer), Duration::from_secs(3)).await,
        "offer {last_offer:#x} must settle on the live session"
    );
    wait_for_slot_idle(&fixture.callee, &peer).await;
    let prompts_before = probe.opened.load(Relaxed);

    // The buffered offer's window passes while its candidate waits.
    sleep((CALLEE_OFFER_WINDOW + DEADLINE_SLACK).saturating_sub(buffered_at.elapsed())).await;
    fixture
        .predecessor
        .close(0u32.into(), b"predecessor path lost");
    wait_for_log_line(
        &[
            "session_collision_candidate_promoted",
            &fixture.predecessor_id.to_string(),
        ],
        "the candidate takes over",
    )
    .await;
    let answer = read_scripted_control_within(&mut candidate_recv, Duration::from_secs(5)).await;
    let prompted = probe.opened.load(Relaxed) > prompts_before;
    let slot = slot_state(&fixture.callee);

    fixture.callee.telepathy.shutdown().await;
    candidate.close(0u32.into(), b"test done");
    fixture.endpoint.close().await;

    assert!(
        !prompted,
        "a promoted candidate prompted for offer {buffered_offer:#x}, whose window had passed"
    );
    assert_eq!(
        answer,
        Some(ScriptedControl::Reject {
            offer_id: buffered_offer,
            reason: ScriptedRejectReason::Unanswered,
        }),
        "an offer that expired while buffered goes unanswered"
    );
    assert_eq!(slot, CallSlotState::Idle);
}

#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_withdraw_closes_only_the_prompt_for_its_offer() {
    init_test_tracing();
    let mut fixture = ScriptedCallerSession::new().await;
    let peer = fixture.caller.get_peer_id().to_string();
    let probe = fixture.accept_probe.clone();

    // A delayed offer and the withdrawal the caller sent after giving up.
    let late_offer = 0xde1a_7ed0_0000_0001;
    send_scripted_control(&mut fixture.send, ScriptedControl::hello(late_offer)).await;
    send_scripted_control(
        &mut fixture.send,
        ScriptedControl::Withdraw {
            offer_id: late_offer,
        },
    )
    .await;
    let late_settled = holds_within(
        || {
            probe.opened.load(Relaxed) == probe.cancelled.load(Relaxed) && {
                log_settled(&peer, late_offer)
            }
        },
        Duration::from_secs(3),
    )
    .await;
    wait_for_slot_idle(&fixture.callee, &peer).await;

    // A new offer prompts, and a stale withdrawal does not close it.
    let opened_before = probe.opened.load(Relaxed);
    let cancelled_before = probe.cancelled.load(Relaxed);
    let live_offer = 0xde1a_7ed0_0000_0002;
    send_scripted_control(&mut fixture.send, ScriptedControl::hello(live_offer)).await;
    let live_opened = holds_within(
        || probe.opened.load(Relaxed) > opened_before,
        Duration::from_secs(3),
    )
    .await;
    send_scripted_control(
        &mut fixture.send,
        ScriptedControl::Withdraw {
            offer_id: late_offer,
        },
    )
    .await;
    let closed_by_stale = holds_within(
        || probe.cancelled.load(Relaxed) > cancelled_before,
        Duration::from_millis(1500),
    )
    .await;
    let slot_while_live = slot_state(&fixture.callee);

    send_scripted_control(
        &mut fixture.send,
        ScriptedControl::Withdraw {
            offer_id: live_offer,
        },
    )
    .await;
    let closed_by_own = holds_within(
        || probe.cancelled.load(Relaxed) > cancelled_before,
        Duration::from_secs(2),
    )
    .await;
    wait_for_slot_idle(&fixture.callee, &peer).await;
    let accepted = probe.accepted.load(Relaxed);

    fixture.callee.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert!(
        late_settled,
        "a late offer followed by its withdrawal must leave no prompt open"
    );
    assert!(live_opened, "a new offer after the withdrawal must prompt");
    assert!(
        !closed_by_stale,
        "a withdrawal for offer {late_offer:#x} closed the prompt for offer {live_offer:#x}"
    );
    assert_eq!(slot_while_live, CallSlotState::PendingIncoming);
    assert!(
        closed_by_own,
        "withdrawing the live offer must close its prompt"
    );
    assert_eq!(accepted, 0);
}

/// Whether the callee has handled the withdrawal of `offer`.
fn log_settled(peer: &str, offer: u64) -> bool {
    let offer = format!("{offer}");
    !crate::common::log_lines_containing(&["offer_withdrawn", peer, &offer]).is_empty()
}

/// Both directions run at once so that their handshake timeouts overlap. The old peer's
/// count of incoming connections only shows that the dial reached it, because every
/// retransmission after a refusal counts as another one.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_session_2_peer_is_refused_in_both_directions() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let old_key = SecretKey::generate();
    let old_id = old_key.public();
    let old = bind_scripted_peer_with_alpn(relay_map, old_key, SESSION_2_ALPN).await;
    old.online().await;
    shared_address_lookup().add_endpoint_info(old.addr());
    let old_contact = Contact::new("Þórunn on an old build".into(), old_id.to_string()).unwrap();

    let incoming = Arc::new(AtomicUsize::new(0));
    let completed = Arc::new(AtomicUsize::new(0));
    let acceptor = {
        let old = old.clone();
        let incoming = Arc::clone(&incoming);
        let completed = Arc::clone(&completed);
        tokio::spawn(async move {
            while let Some(connection) = old.accept().await {
                incoming.fetch_add(1, Ordering::SeqCst);
                let completed = Arc::clone(&completed);
                tokio::spawn(async move {
                    if connection.await.is_ok() {
                        completed.fetch_add(1, Ordering::SeqCst);
                    }
                });
            }
        })
    };

    let identity = SecretKey::generate();
    let new_id = identity.public();
    let client = build_client(
        relay_map,
        identity,
        vec![old_contact.clone()],
        &CodecConfig::new(true, true, 5.0),
        mock_host(),
        Default::default(),
    )
    .await;

    // The old peer dials the new one, through the relay both share.
    let old_dial = {
        let old = old.clone();
        let relay = old.addr().relay_urls().next().unwrap().clone();
        tokio::spawn(async move {
            let connecting = old
                .connect_with_opts(
                    EndpointAddr::new(new_id).with_relay_url(relay),
                    SESSION_2_ALPN,
                    Default::default(),
                )
                .await
                .map_err(|error| error.to_string())?;
            connecting.await.map_err(|error| error.to_string())
        })
    };

    client
        .telepathy
        .try_start_session(&old_contact)
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(45),
        client
            .session_status_probe
            .wait_for(old_id.as_bytes(), SessionStatus::Inactive),
    )
    .await
    .expect("the new peer must report the old peer as unreachable");
    let peer = old_id.to_string();
    let dials_at_inactive = client
        .session_status_probe
        .connecting_count(old_id.as_bytes());
    let connects_at_inactive =
        crate::common::log_lines_containing(&["connect_failed", &peer]).len() + 1;
    let old_dial = tokio::time::timeout(Duration::from_secs(45), old_dial)
        .await
        .expect("the old peer's dial must settle")
        .expect("the old peer's dial task");
    sleep(Duration::from_secs(3)).await;
    let dials_later = client
        .session_status_probe
        .connecting_count(old_id.as_bytes());
    let abandoned = crate::common::log_lines_containing(&["connect_abandoned", &peer]).len();
    let reached_old_peer = incoming.load(Ordering::SeqCst);
    let session = client.telepathy.session_id(&old_id).await;
    let call = client.telepathy.start_call(&old_contact).await;

    tokio::time::timeout(Duration::from_secs(10), client.telepathy.shutdown())
        .await
        .expect("the new peer shuts down cleanly");
    old.close().await;
    acceptor.abort();

    assert!(
        old_dial.is_err(),
        "a session/2 dial must not connect to a session/3 peer"
    );
    assert_eq!(
        completed.load(Ordering::SeqCst),
        0,
        "a session/3 dial must not complete a session/2 handshake"
    );
    assert!(
        reached_old_peer > 0,
        "the new peer's dial must reach the old peer"
    );
    assert_eq!(dials_at_inactive, 1, "the new peer dials the old peer once");
    assert!(
        (1..=5).contains(&connects_at_inactive),
        "the new peer's dial must make a bounded number of connect attempts, made \
         {connects_at_inactive}"
    );
    assert_eq!(
        (dials_later, abandoned),
        (dials_at_inactive, 1),
        "the new peer must not keep re-dialing an unreachable old peer"
    );
    assert_eq!(session, None, "no session is admitted for the old peer");
    assert_eq!(
        call.expect_err("no call can start without a session")
            .to_string(),
        "No session found for contact"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_unanswered_prompt_ends_the_callers_offer_as_not_answered() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("Kalani Akana".to_string(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Dương Thị Hà".to_string(), key_b.public().to_string()).unwrap();
    let states_a = Arc::new(Mutex::new(Vec::new()));
    let probe_b = PendingAcceptProbe::default();
    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        mock_host(),
        states_a.clone(),
    )
    .await;
    let client_b = build_client_with_accept_probe(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        mock_host(),
        Arc::new(Mutex::new(Vec::new())),
        probe_b.clone(),
    )
    .await;
    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    let started = Instant::now();
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("A places the call");
    probe_b.wait_opened().await;
    probe_b.wait_cancelled().await;
    let ended = holds_within(|| call_ended(&states_a).is_some(), Duration::from_secs(5)).await;
    let ended_at = started.elapsed();
    let outcome = call_ended(&states_a);

    if !ended {
        client_a.telepathy.end_call().await;
    }
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;

    assert_eq!(
        outcome,
        Some((
            format!("{} did not respond to the call", contact_b.nickname()),
            true
        ))
    );
    assert!(
        ended_at < CALLEE_OFFER_WINDOW + CALLER_OFFER_MARGIN,
        "the callee's expiry must end the offer before the caller's own deadline; ended at \
         {ended_at:?}"
    );
}

/// Finding `session-1` in `docs/findings/2026-12-18-network-race-audit/session.md`.
#[tokio::test(flavor = "multi_thread")]
async fn race_audit_session_promoted_candidate_prompts_for_offer_abandoned_while_parked() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    // A < B, so B's dial to A loses the connection tiebreaker and is deferred
    // behind the live predecessor instead of replacing it.
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() < key_b.public() {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new(
        "audit-session-caller-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "audit-session-callee-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let accept_probe = PendingAcceptProbe::default();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));

    let client_a = build_client_with_accept_probe(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        mock_host(),
        call_states_a.clone(),
        accept_probe.clone(),
    )
    .await;
    let endpoint_b = bind_scripted_peer(relay_map, key_b).await;

    // The predecessor: B's first connection to A, idle.
    let (predecessor, _predecessor_send, _predecessor_recv) =
        open_scripted_session(&endpoint_b, peer_a).await;
    client_a
        .session_status_probe
        .wait_for(
            peer_b.as_bytes(),
            SessionStatus::Connected {
                relayed: false,
                remote_address: String::new(),
            },
        )
        .await;
    let predecessor_id = client_a
        .telepathy
        .session_id(&peer_b)
        .await
        .expect("the predecessor must be published");
    assert_call_slot_idle(&client_a, "precondition: the predecessor session is idle");

    // B reconnects (remote restart, network change): the new connection parks
    // behind the predecessor that has not noticed the peer moved on.
    let (candidate, mut candidate_send, _candidate_recv) =
        open_scripted_session(&endpoint_b, peer_a).await;
    wait_for_log_line(
        &[
            "session_collision_deferred_candidate",
            &peer_b.to_string(),
            &predecessor_id.to_string(),
        ],
        "the replacement must park behind the live predecessor",
    )
    .await;
    wait_for_log_line(
        &["session_candidate_keepalive_received", &peer_b.to_string()],
        "the candidate must reach its deferred control-stream loop",
    )
    .await;

    send_scripted_control(
        &mut candidate_send,
        ScriptedControl::hello(0x5a17_c0de_0001),
    )
    .await;
    wait_for_log_line(
        &[
            "session_candidate_message_buffered",
            &peer_b.to_string(),
            &predecessor_id.to_string(),
        ],
        "the offer must be buffered on the parked candidate",
    )
    .await;
    assert_eq!(
        accept_probe.opened.load(Relaxed),
        0,
        "precondition: a parked candidate must not prompt before promotion"
    );

    // The caller's deadline passes, and no withdrawal tells A so.
    sleep(HELLO_TIMEOUT + Duration::from_secs(1)).await;

    predecessor.close(0u32.into(), b"predecessor stopped");
    wait_for_log_line(
        &[
            "session_collision_candidate_promoted",
            &predecessor_id.to_string(),
        ],
        "the parked candidate must be promoted once the predecessor finishes",
    )
    .await;

    let prompted = holds_within(
        || accept_probe.opened.load(Relaxed) > 0,
        Duration::from_secs(3),
    )
    .await;
    let states = call_state_snapshot(&call_states_a);
    let prompt_count = accept_probe.opened.load(Relaxed);

    if prompted {
        // Release the pending slot so the client can shut down cleanly.
        let _ = tokio::time::timeout(Duration::from_secs(5), client_a.telepathy.end_call()).await;
    }
    client_a.telepathy.shutdown().await;
    candidate.close(0u32.into(), b"test done");
    endpoint_b.close().await;

    assert_eq!(
        prompt_count, 0,
        "session-1: a promoted deferred candidate raised an accept prompt for an offer \
         whose caller deadline (HELLO_TIMEOUT = 10 s) elapsed while the candidate was parked; \
         expected the stale buffered offer to be discarded, observed {prompt_count} prompt(s) \
         (accepting it opens a one-sided call); call states recorded: {states:?}"
    );
}

/// Reads control messages until the next `Hello` and returns its ringtone.
async fn next_ringtone(recv: &mut ScriptedRecv) -> Option<Vec<u8>> {
    loop {
        match read_scripted_control(recv).await {
            ScriptedControl::Hello { ringtone, .. } => return ringtone,
            _ => continue,
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_never_carries_a_ringtone_that_is_not_sea() {
    init_test_tracing();
    let mut fixture = scripted_callee("Zoë Castellanos", "Ngozi Adébáyọ̀").await;
    let caller = &fixture.caller.telepathy;
    caller
        .set_custom_ringtone(Some(RINGTONE.to_vec()))
        .expect("a SEA file is accepted");

    let mut too_large = RINGTONE.to_vec();
    too_large.resize(4 * 1024 * 1024 + 1, 0);
    let refused = [
        ("no bytes", Vec::new()),
        ("a text file", b"Einkaufsliste: Brot, K\xc3\xa4se".to_vec()),
        ("a WAV header", b"RIFF\x24\0\0\0WAVEfmt \x10\0\0\0".to_vec()),
        ("a SEA header cut short", RINGTONE[..13].to_vec()),
        ("a SEA header without a sound", RINGTONE[..14].to_vec()),
        (
            "a SEA file cut short",
            RINGTONE[..RINGTONE.len() - 7].to_vec(),
        ),
        (
            "a SEA file with a damaged chunk",
            [&RINGTONE[..14], &[0; 4096]].concat(),
        ),
        ("a SEA file over 4 MiB", too_large),
    ];
    let accepted: Vec<&str> = refused
        .into_iter()
        .filter(|(_, bytes)| caller.set_custom_ringtone(Some(bytes.clone())).is_ok())
        .map(|(name, _)| name)
        .collect();

    caller
        .start_call(&fixture.callee)
        .await
        .expect("the caller places an offer");
    let sent = next_ringtone(&mut fixture.recv).await;
    caller.end_call().await;
    wait_for_slot_idle(&fixture.caller, &fixture.callee.get_peer_id().to_string()).await;

    caller
        .set_custom_ringtone(None)
        .expect("a ringtone can be removed");
    caller
        .start_call(&fixture.callee)
        .await
        .expect("the caller places another offer");
    let sent_after_removal = next_ringtone(&mut fixture.recv).await;
    caller.end_call().await;
    caller.shutdown().await;
    fixture.endpoint.close().await;

    assert!(accepted.is_empty(), "the setter accepted {accepted:?}");
    assert!(
        sent.as_deref() == Some(RINGTONE),
        "the offer must carry the last accepted ringtone"
    );
    assert_eq!(sent_after_removal, None);
}

/// Finding `session-2` in `docs/findings/2026-12-18-network-race-audit/session.md`.
#[tokio::test(flavor = "multi_thread")]
async fn race_audit_session_caller_keeps_ringing_after_callee_prompt_expired() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new(
        "audit-ringtone-caller-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "audit-ringtone-callee-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let accept_probe = PendingAcceptProbe::default();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        mock_host(),
        call_states_a.clone(),
    )
    .await;
    client_a
        .telepathy
        .set_custom_ringtone(Some(RINGTONE.to_vec()))
        .expect("a SEA file is accepted");
    let client_b = build_client_with_accept_probe(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        mock_host(),
        call_states_b.clone(),
        accept_probe.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    let started = Instant::now();
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("client_a starts the call");
    tokio::time::timeout(Duration::from_secs(5), accept_probe.wait_opened())
        .await
        .expect("precondition: the callee's accept prompt opens");
    let prompt_opened_at = started.elapsed();

    tokio::time::timeout(
        HELLO_TIMEOUT + Duration::from_secs(5),
        accept_probe.wait_cancelled(),
    )
    .await
    .expect("the callee's prompt must expire on its own");
    let prompt_closed_at = started.elapsed();
    wait_for_log_line(
        &["accept_prompt_offer_expired"],
        "the prompt closed by expiry",
    )
    .await;
    // The prompt is cancelled before the pending slot is released.
    wait_for_slot_idle(&client_b, &contact_a.get_peer_id().to_string()).await;

    let caller_told = holds_within(
        || {
            call_state_snapshot(&call_states_a)
                .iter()
                .any(|state| matches!(state, CallState::CallEnded(..)))
        },
        Duration::from_secs(4),
    )
    .await;
    let checked_at = started.elapsed();

    if !caller_told {
        // End the caller's still-pending negotiation so both clients shut down.
        let _ = tokio::time::timeout(Duration::from_secs(10), client_a.telepathy.end_call()).await;
    }
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;

    assert!(
        caller_told,
        "session-2: the caller was still ringing {checked_at:?} after `start_call` although the callee's \
         prompt had expired at {prompt_closed_at:?} (opened at {prompt_opened_at:?}); expected the caller to \
         learn the offer is dead within a few seconds of the callee's prompt expiring, observed no \
         CallEnded (it arrives only at the ringtone-extended HELLO_TIMEOUT of 20 s); caller states: {:?}",
        call_state_snapshot(&call_states_a)
    );
}

/// Both users call each other and the peer hangs up, on a connection that waits, while the app
/// holds its answer for a dial of its own that is about to win. The app must not start the call
/// of a peer that has left. The user's own call goes on, and the peer can still take it.
#[tokio::test(flavor = "multi_thread")]
async fn a_crossing_offer_withdrawn_before_the_held_answer_leaves_the_users_call() {
    crossing_offer_withdrawn_before_the_held_answer(0).await;
}

/// The same when the peer then withdraws more offers than the app remembers, so it has
/// forgotten the one that it is about to answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_withdrawn_crossing_offer_is_not_answered_once_it_is_forgotten() {
    /// `INCOMING_OFFERS_PER_PEER` in `directory/continuity.rs`.
    const OFFERS_REMEMBERED: u64 = 16;
    crossing_offer_withdrawn_before_the_held_answer(OFFERS_REMEMBERED).await;
}

async fn crossing_offer_withdrawn_before_the_held_answer(later_withdrawals: u64) {
    init_test_tracing();
    const CROSSING: u64 = 0x0ff3_5c0d_e000_0002;
    for _ in 0..20 {
        let ParkedWinningDial {
            callee,
            callee_id: app,
            states,
            caller,
            endpoint,
            connection: first,
            send: _first_send,
            mut recv,
            ..
        } = ParkedWinningDial::new().await;
        let peer = caller.get_peer_id().to_string();
        callee.telepathy.start_call(&caller).await.unwrap();
        let ScriptedControl::Hello { offer_id: own, .. } = read_scripted_control(&mut recv).await
        else {
            panic!("the app offers the user's call");
        };

        // The peer's offer waits on a second connection, which takes over with the user's call.
        // It finds both and takes either first.
        let offer = ScriptedControl::hello(CROSSING);
        let (second, mut send, mut recv) = open_scripted_session_with(&endpoint, app, offer).await;
        wait_for_log_line(
            &["session_candidate_message_buffered", &peer],
            "the second connection waits with the offer",
        )
        .await;
        first.close(0_u32.into(), b"the peer moved");
        let held = holds_within(
            || !log_lines_containing(&["hello_ack_held_for_winning_dial", &peer]).is_empty(),
            Duration::from_secs(5),
        );
        let holds_its_answer = tokio::select! {
            held = held => held,
            // The user's own offer went first, and the app answers the peer's at once.
            _ = read_scripted_control(&mut recv) => false,
        };
        if !holds_its_answer {
            callee.telepathy.shutdown().await;
            endpoint.close().await;
            continue;
        }

        let withdrawal = ScriptedControl::Withdraw { offer_id: CROSSING };
        let mut third = open_scripted_session_with(&endpoint, app, withdrawal).await;
        for later in 1..=later_withdrawals {
            let offer_id = CROSSING + later;
            send_scripted_control(&mut third.1, ScriptedControl::Withdraw { offer_id }).await;
        }
        let last = (CROSSING + later_withdrawals).to_string();
        wait_for_log_line(
            &["session_candidate_offer_withdrawn", &peer, &last],
            "the third connection is read",
        )
        .await;

        // The app holds an answer for up to five seconds.
        let next = read_scripted_control_within(&mut recv, Duration::from_secs(10)).await;
        assert!(
            matches!(next, Some(ScriptedControl::Hello { offer_id, .. }) if offer_id == own),
            "the user's call goes on with its own offer: {next:?}"
        );
        assert_eq!(slot_state(&callee), CallSlotState::PendingOutgoing);
        send_scripted_control(&mut send, ScriptedControl::hello_ack(own)).await;
        let connected = || {
            call_state_snapshot(&states)
                .iter()
                .any(|state| matches!(state, CallState::Connected))
        };
        assert!(holds_within(connected, Duration::from_secs(10)).await);
        assert_eq!(call_ended(&states), None);
        callee.telepathy.shutdown().await;
        endpoint.close().await;
        drop((second, third));
        return;
    }
    panic!("the app never took the peer's offer first");
}

/// The callee wrote chat and stopped a share before it read the caller's hang-up, so the
/// caller reads both while its next offer waits for an answer.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_01_messages_of_the_previous_call_leave_the_next_offer_waiting() {
    init_test_tracing();
    let mut fixture = scripted_callee("Aoife Ní Bhriain", "Kwabena Owusu-Ansah").await;
    let caller = &fixture.caller;
    let callee_peer = fixture.callee.get_peer_id().to_string();

    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    let first_offer = next_offer(&mut fixture.recv).await;
    send_scripted_control(&mut fixture.send, ScriptedControl::hello_ack(first_offer)).await;
    wait_for_connected(&fixture.caller_states, "the first call").await;
    caller.telepathy.end_call().await;
    wait_for_slot_idle(caller, &callee_peer).await;

    fixture.caller_states.lock().unwrap().clear();
    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    let second_offer = next_offer(&mut fixture.recv).await;
    let late_chat = ScriptedControl::Chat {
        text: "Vergiss den Schlüssel nicht 🔑".into(),
        attachments: vec![],
    };
    // `VideoMessage::Stop(VideoTerminalReason::Teardown)` at revision one.
    let late_share_stop = ScriptedControl::Video {
        session_id: [0x5c; 16],
        revision: 1,
        opens_session: false,
        body: vec![0x03, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00],
    };
    for late in [late_chat, late_share_stop] {
        send_scripted_control(&mut fixture.send, late).await;
    }
    send_scripted_control(&mut fixture.send, ScriptedControl::hello_ack(second_offer)).await;

    let settled = || !call_state_snapshot(&fixture.caller_states).is_empty();
    assert!(holds_within(settled, Duration::from_secs(10)).await);
    let states = call_state_snapshot(&fixture.caller_states);
    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert!(
        matches!(states.as_slice(), [CallState::Connected]),
        "the second call connects: {states:?}"
    );
}

/// From a second before the caller's deadline the callee writes answers to another offer
/// without a pause. The caller logs each one, so it reads more slowly than the callee
/// writes and always has one waiting when the deadline passes.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_02_an_offer_expires_while_the_callee_keeps_writing() {
    init_test_tracing();
    let mut fixture = scripted_callee("Yevheniia Kovalenko", "Tadhg Ó Súilleabháin").await;
    let caller = &fixture.caller;

    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    let offer_id = next_offer(&mut fixture.recv).await;
    let offered = Instant::now();
    let caller_window = HELLO_TIMEOUT + CALLER_OFFER_MARGIN;
    let ahead = Duration::from_secs(1);
    sleep(caller_window - ahead).await;
    let another_offer = ScriptedControl::Busy {
        offer_id: offer_id.wrapping_add(1),
    };
    // A deadline that waits for a pause in the reading comes more than a second late.
    let on_time = Duration::from_millis(600);
    let ends = holds_within(
        || call_ended(&fixture.caller_states).is_some(),
        ahead + on_time,
    );
    let expired = tokio::select! {
        expired = ends => expired,
        () = write_without_pause(&mut fixture.send, another_offer) => {
            panic!("the caller closed the session")
        }
    };
    let waited = offered.elapsed();
    let end = call_ended(&fixture.caller_states);
    caller.telepathy.end_call().await;
    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert!(expired, "the offer is still open after {waited:?}");
    assert!(waited >= caller_window - DEADLINE_SLACK, "{waited:?}");
    let unanswered = format!("{} did not respond to the call", fixture.callee.nickname());
    assert_eq!(end, Some((unanswered, true)));
}

/// What a scripted callee reads within two seconds, for a caller that ends its offer.
async fn said_within_two_seconds(recv: &mut ScriptedRecv) -> Vec<ScriptedControl> {
    let mut said = Vec::new();
    let until = Instant::now() + Duration::from_secs(2);
    while let Some(message) =
        read_scripted_control_within(recv, until.saturating_duration_since(Instant::now())).await
    {
        said.push(message);
    }
    said
}

/// The callee answered, so it is in the call. The caller cannot use the answer and has to
/// leave in a way that ends the callee's call.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_04_a_caller_that_refuses_an_answer_withdraws_its_offer() {
    init_test_tracing();
    let mut fixture = scripted_callee("Božena Němcová", "Thabo Mokoena").await;
    let caller = &fixture.caller;

    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    let offer_id = next_offer(&mut fixture.recv).await;
    let unusable_answer = ScriptedControl::HelloAck {
        sample_rate: 48_000,
        codec_enabled: true,
        vbr: true,
        residual_bits: 9.0,
        offer_id,
    };
    send_scripted_control(&mut fixture.send, unusable_answer).await;

    let said = said_within_two_seconds(&mut fixture.recv).await;
    let end = call_ended(&fixture.caller_states);
    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert_eq!(said, [ScriptedControl::Withdraw { offer_id }]);
    let unexpected = format!(
        "Received an unexpected message from {}",
        fixture.callee.nickname()
    );
    assert_eq!(end, Some((unexpected, true)));
}

/// The callee's prompt is still open when the caller reads something it cannot decode and
/// ends its call.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_04_a_caller_that_cannot_read_the_callee_withdraws_its_offer() {
    init_test_tracing();
    let mut fixture = scripted_callee("Siobhán Ó Ceallaigh", "Lương Văn Hải").await;
    let caller = &fixture.caller;

    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    let offer_id = next_offer(&mut fixture.recv).await;
    let no_message_has_this_tag = tokio_util::bytes::Bytes::from_static(&[0xff; 4]);
    fixture.send.send(no_message_has_this_tag).await.unwrap();

    let said = said_within_two_seconds(&mut fixture.recv).await;
    let end = call_ended(&fixture.caller_states);
    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert_eq!(said, [ScriptedControl::Withdraw { offer_id }]);
    assert_eq!(
        end,
        Some(("The call ended unexpectedly".to_string(), false))
    );
}

/// The call runs when the app reads something it cannot decode and ends its side of it.
/// The peer is still in the call.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_13_a_call_that_ends_on_an_unreadable_message_says_goodbye() {
    /// `GoodbyeReason::Error`.
    const ERROR: u32 = 2;
    init_test_tracing();
    let mut fixture = scripted_callee("Zsófia Horváth", "Chukwuemeka Nwosu").await;
    let caller = &fixture.caller;
    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    let offer_id = next_offer(&mut fixture.recv).await;
    send_scripted_control(&mut fixture.send, ScriptedControl::hello_ack(offer_id)).await;
    wait_for_connected(&fixture.caller_states, "the call").await;

    let no_message_has_this_tag = tokio_util::bytes::Bytes::from_static(&[0xff; 4]);
    fixture.send.send(no_message_has_this_tag).await.unwrap();

    let said = said_within_two_seconds(&mut fixture.recv).await;
    let end = call_ended(&fixture.caller_states);
    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert_eq!(said, [ScriptedControl::Goodbye { reason: ERROR }]);
    assert_eq!(
        end,
        Some(("The call ended unexpectedly".to_string(), false))
    );
}

/// The app leaves a call over a message it cannot read, which it tells the peer with a
/// goodbye, and the user calls again at once. Returns the id of the next offer.
async fn redial_after_an_unreadable_message(fixture: &mut ScriptedCallee) -> u64 {
    let caller = &fixture.caller;
    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    let offer_id = next_offer(&mut fixture.recv).await;
    send_scripted_control(&mut fixture.send, ScriptedControl::hello_ack(offer_id)).await;
    wait_for_connected(&fixture.caller_states, "the call").await;
    let no_message_has_this_tag = tokio_util::bytes::Bytes::from_static(&[0xff; 4]);
    fixture.send.send(no_message_has_this_tag).await.unwrap();
    let idle = || slot_state(caller) == CallSlotState::Idle;
    assert!(
        holds_within(idle, Duration::from_secs(5)).await,
        "the unreadable message ends the call"
    );

    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    next_offer(&mut fixture.recv).await
}

/// The peer left the call in the same moment as the app, with the first of `goodbyes`. That
/// goodbye arrives during the user's next call, which neither it nor one more may end
/// before the peer's answer.
async fn the_next_call_starts_after_crossing_goodbyes(goodbyes: &[u32]) {
    init_test_tracing();
    let mut fixture = scripted_callee("Madis Kõiv", "Thandiwe Mokoena").await;
    let next_offer_id = redial_after_an_unreadable_message(&mut fixture).await;
    for &reason in goodbyes {
        send_scripted_control(&mut fixture.send, ScriptedControl::Goodbye { reason }).await;
    }
    send_scripted_control(&mut fixture.send, ScriptedControl::hello_ack(next_offer_id)).await;
    let caller = &fixture.caller;
    let active = || slot_state(caller) == CallSlotState::ActiveDirect;
    let answered = holds_within(active, Duration::from_secs(5)).await;
    let slot = slot_state(caller);
    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert!(
        answered,
        "the next call must start when the peer answers it, and its slot is {slot:?}"
    );
}

/// A released callee whose user accepted answers with a goodbye alone when its setup
/// fails. The user has to read the reason of the last of `goodbyes` long before the offer's
/// deadline, and the callee hears that the caller gave the offer up.
async fn the_next_call_ends_with_the_reason_of_its_last_goodbye(goodbyes: &[u32], because: &str) {
    init_test_tracing();
    let mut fixture = scripted_callee("Aroha Ngata", "Lindiwe Dlamini").await;
    let offer_id = redial_after_an_unreadable_message(&mut fixture).await;
    for &reason in goodbyes {
        send_scripted_control(&mut fixture.send, ScriptedControl::Goodbye { reason }).await;
    }
    let given_up = read_scripted_control(&mut fixture.recv).await;
    let ends = || {
        call_state_snapshot(&fixture.caller_states)
            .into_iter()
            .filter_map(|state| match state {
                CallState::CallEnded(message, remote) => Some((message, remote)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let ended = holds_within(|| ends().len() == 2, Duration::from_secs(5)).await;
    let ends = ends();
    fixture.caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert_eq!(given_up, ScriptedControl::Withdraw { offer_id });
    assert!(ended, "the goodbye must end the next call, got {ends:?}");
    let not_accepted = format!(
        "{} did not accept the call because of {because}",
        fixture.callee.nickname()
    );
    assert_eq!(ends[1], (not_accepted, true));
}

#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_13_a_goodbye_that_crosses_the_error_goodbye_leaves_the_next_call_ringing() {
    /// `GoodbyeReason::None`.
    const HUNG_UP: u32 = 3;
    the_next_call_starts_after_crossing_goodbyes(&[HUNG_UP]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_an_error_goodbye_that_crosses_ours_leaves_the_next_call_ringing() {
    /// `GoodbyeReason::Error`.
    const ERROR: u32 = 2;
    the_next_call_starts_after_crossing_goodbyes(&[ERROR]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_a_device_goodbye_that_crosses_ours_leaves_the_next_call_ringing() {
    /// `GoodbyeReason::AudioDeviceError`.
    const DEVICE_FAILED: u32 = 1;
    the_next_call_starts_after_crossing_goodbyes(&[DEVICE_FAILED]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_an_error_goodbye_that_answers_the_next_call_ends_it_with_its_reason() {
    /// `GoodbyeReason::Error`.
    const ERROR: u32 = 2;
    the_next_call_ends_with_the_reason_of_its_last_goodbye(&[ERROR], "an unexpected problem").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_a_device_goodbye_that_answers_the_next_call_ends_it_with_its_reason() {
    /// `GoodbyeReason::AudioDeviceError`.
    const DEVICE_FAILED: u32 = 1;
    let because = "an audio device problem";
    the_next_call_ends_with_the_reason_of_its_last_goodbye(&[DEVICE_FAILED], because).await;
}

/// The callee's answer can be a second goodbye, behind the one for the previous call.
/// It is no answer that keeps the call, so both wait for one until the first deadline.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_two_goodbyes_ahead_of_the_answer_leave_the_next_call_ringing() {
    /// `GoodbyeReason::Error`.
    const ERROR: u32 = 2;
    /// `GoodbyeReason::AudioDeviceError`.
    const DEVICE_FAILED: u32 = 1;
    the_next_call_starts_after_crossing_goodbyes(&[ERROR, DEVICE_FAILED]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_two_goodbyes_and_no_answer_end_the_next_call_with_the_later_reason() {
    /// `GoodbyeReason::Error`.
    const ERROR: u32 = 2;
    /// `GoodbyeReason::AudioDeviceError`.
    const DEVICE_FAILED: u32 = 1;
    let because = "an audio device problem";
    the_next_call_ends_with_the_reason_of_its_last_goodbye(&[ERROR, DEVICE_FAILED], because).await;
}

/// A peer that says goodbye again and again cannot keep the offer waiting. The wait of the
/// first goodbye ends while later ones still arrive.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_more_goodbyes_do_not_extend_the_wait_of_the_first() {
    /// `GoodbyeReason::Error`.
    const ERROR: u32 = 2;
    init_test_tracing();
    let mut fixture = scripted_callee("Tuğba Yıldız", "Oluwaseun Okonkwo").await;
    let offer_id = redial_after_an_unreadable_message(&mut fixture).await;
    let mut given_up = None;
    // Each goodbye comes well inside the wait that the one before it would start.
    for _ in 0..10 {
        send_scripted_control(
            &mut fixture.send,
            ScriptedControl::Goodbye { reason: ERROR },
        )
        .await;
        given_up =
            read_scripted_control_within(&mut fixture.recv, Duration::from_millis(200)).await;
        if given_up.is_some() {
            break;
        }
    }
    fixture.caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert_eq!(given_up, Some(ScriptedControl::Withdraw { offer_id }));
}

/// The goodbye was the one for the previous call after all, and the callee's user accepts
/// the offer after the caller has given it up. The callee must neither ring on nor stay
/// in a call that the caller is not in.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_a_caller_that_gives_up_after_a_held_goodbye_tells_the_callee() {
    /// `GoodbyeReason::Error`.
    const ERROR: u32 = 2;
    /// `GoodbyeReason::None`.
    const HUNG_UP: u32 = 3;
    init_test_tracing();
    let mut fixture = scripted_callee("Ingrid Sæther", "Babajide Adeyemi").await;
    let offer_id = redial_after_an_unreadable_message(&mut fixture).await;
    send_scripted_control(
        &mut fixture.send,
        ScriptedControl::Goodbye { reason: ERROR },
    )
    .await;

    let given_up = read_scripted_control(&mut fixture.recv).await;
    send_scripted_control(&mut fixture.send, ScriptedControl::hello_ack(offer_id)).await;
    let late_answer_heard = read_scripted_control(&mut fixture.recv).await;
    let slot = slot_state(&fixture.caller);
    fixture.caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert_eq!(given_up, ScriptedControl::Withdraw { offer_id });
    assert_eq!(
        late_answer_heard,
        ScriptedControl::Goodbye { reason: HUNG_UP }
    );
    assert_eq!(slot, CallSlotState::Idle);
}

/// The peer sends every message in an order no app does, with offer ids of its own, of
/// the user's calls and of no call, while the user calls, accepts and hangs up. Whatever
/// that leads to, a hang-up frees the call slot and the session still carries a call.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_stress_messages_in_any_order_leave_the_session_usable() {
    init_test_tracing();
    let seeds = std::env::var("MS_CALLS_STORM_SEEDS").unwrap_or_else(|_| "20261227".into());
    for seed in seeds.split(',') {
        let seed: u64 = seed.trim().parse().expect("seeds are numbers");
        messages_in_any_order(seed).await;
    }
}

async fn messages_in_any_order(seed: u64) {
    const STEPS: usize = 400;
    let mut random = Xorshift(seed | 1);
    let ScriptedCallerSession {
        callee: app,
        accept_probe: prompts,
        caller: peer,
        endpoint,
        predecessor: _connection,
        mut send,
        _recv: mut recv,
        ..
    } = ScriptedCallerSession::new().await;
    // The peer keeps reading, and remembers the offers of the user's calls.
    let own_offers = Arc::new(Mutex::new(Vec::new()));
    let reader = tokio::spawn({
        let own_offers = Arc::clone(&own_offers);
        async move {
            while let Some(Ok(frame)) = recv.next().await {
                if let Ok(ScriptedControl::Hello { offer_id, .. }) =
                    ScriptedControl::read_from_buffer(&frame)
                {
                    own_offers.lock().unwrap().push(offer_id);
                }
            }
        }
    });

    for step in 0..STEPS {
        let offer_id = match random.below(3) {
            0 => 0x51a7_0000 + random.below(4),
            1 => random.next(),
            _ => {
                let own = own_offers.lock().unwrap();
                own.last().copied().unwrap_or(0x51a7_0000)
            }
        };
        let message = match random.below(14) {
            0 | 1 => Some(ScriptedControl::hello(offer_id)),
            2 | 3 => Some(ScriptedControl::hello_ack(offer_id)),
            4 => Some(ScriptedControl::Reject {
                offer_id,
                reason: ScriptedRejectReason::Declined,
            }),
            5 => Some(ScriptedControl::Busy { offer_id }),
            6 => Some(ScriptedControl::Goodbye {
                reason: random.below(6) as u32,
            }),
            7 => Some(ScriptedControl::Withdraw { offer_id }),
            8 => Some(ScriptedControl::Chat {
                text: format!("Schritt {step} — ça va ?"),
                attachments: vec![],
            }),
            9 => Some(ScriptedControl::KeepAlive),
            10 => {
                let no_message_has_this_tag = tokio_util::bytes::Bytes::from_static(&[0xff; 4]);
                send.send(no_message_has_this_tag).await.unwrap();
                None
            }
            _ => None,
        };
        if let Some(message) = message {
            send_scripted_control(&mut send, message).await;
        }
        match random.below(12) {
            0 | 1 => _ = app.telepathy.start_call(&peer).await,
            2 => app.telepathy.end_call().await,
            3 | 4 => prompts.accept(),
            _ => {}
        }
        if random.below(4) == 0 {
            sleep(Duration::from_millis(random.below(8))).await;
        }
    }

    // The peer is silent from here on. A prompt may still open for what it sent last, and
    // an accept from above may answer it.
    let idle = || slot_state(&app) == CallSlotState::Idle;
    let settle_by = Instant::now() + HELLO_TIMEOUT + CALLER_OFFER_MARGIN + DEADLINE_SLACK;
    loop {
        app.telepathy.end_call().await;
        if holds_within(|| !idle(), Duration::from_millis(600)).await {
            assert!(
                Instant::now() < settle_by,
                "seed {seed}: the call slot is still {:?} after the user hung up",
                slot_state(&app)
            );
        } else {
            break;
        }
    }

    let offers_before = own_offers.lock().unwrap().len();
    app.telepathy.start_call(&peer).await.unwrap();
    let offered = || own_offers.lock().unwrap().len() > offers_before;
    assert!(
        holds_within(offered, Duration::from_secs(5)).await,
        "seed {seed}: the session no longer carries the user's offer"
    );
    let offer_id = *own_offers.lock().unwrap().last().unwrap();
    send_scripted_control(&mut send, ScriptedControl::hello_ack(offer_id)).await;
    let active = || slot_state(&app) == CallSlotState::ActiveDirect;
    assert!(
        holds_within(active, Duration::from_secs(5)).await,
        "seed {seed}: the answered call did not start: {:?}",
        slot_state(&app)
    );
    app.telepathy.end_call().await;
    assert!(holds_within(idle, Duration::from_secs(5)).await);

    tokio::time::timeout(Duration::from_secs(10), app.telepathy.shutdown())
        .await
        .unwrap_or_else(|_| panic!("seed {seed}: shutdown did not finish"));
    endpoint.close().await;
    reader.abort();
}
