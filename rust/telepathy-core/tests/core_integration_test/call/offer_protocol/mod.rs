//! Offer-scoped answers and withdrawals, and the one deadline each side keeps per offer.
//! The peer under test is real and the other one is usually scripted.

mod any_order;
mod buffered_offer;
mod deadlines;
mod goodbye_grace;
mod held_answer;
mod offer_ids;
mod parked_prompt;
mod replaced_session;
mod unreadable_messages;
mod wire_format;

use crate::harness::{
    CallbackSpec, ClientHarness, DEFAULT_SAMPLE_RATE, PendingAcceptProbe, ScriptedControl,
    ScriptedRecv, ScriptedSend, bind_scripted_peer, build_client, build_client_with,
    build_client_with_accept_probe, call_state_snapshot, open_scripted_session,
    read_scripted_control, send_scripted_control, shared_address_lookup, shared_relay_map,
    wait_for_log_line,
};
use futures_util::StreamExt;
use iroh::endpoint::Connection;
use iroh::{Endpoint, PublicKey, SecretKey};
use speedy::Readable;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};
use tokio::time::{Instant, sleep};

/// The callee's window for an offer, from the moment it first receives the
/// `Hello` (`HELLO_TIMEOUT` in `engine/mod.rs`).
const CALLEE_OFFER_WINDOW: Duration = Duration::from_secs(10);

/// `HELLO_TIMEOUT` in `engine/mod.rs`.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// How much longer than the callee the caller waits, so expiry is normally
/// decided (and reported) by the callee (`OFFER_ANSWER_MARGIN`).
const CALLER_OFFER_MARGIN: Duration = Duration::from_secs(2);

/// Scheduling slack allowed on top of a deadline.
const DEADLINE_SLACK: Duration = Duration::from_millis(1500);

/// `GoodbyeReason::SessionReplaced`.
const SESSION_REPLACED: u32 = 4;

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
