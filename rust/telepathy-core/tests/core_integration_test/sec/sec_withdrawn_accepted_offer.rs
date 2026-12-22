//! A withdrawal the callee has observed must outlive the answer the user gave to
//! the same offer: once the caller withdraws an accepted offer, a replayed
//! `Hello` for it must never reuse that answer, whatever else the caller sends
//! in between.
//!
//! Fingerprint: `session.negotiation:withdrawn-accepted-offer-tombstone-eviction`.

use crate::common::{
    ClientHarness, DEFAULT_SAMPLE_RATE, PendingAcceptProbe, build_client_with_accept_probe,
    call_state_snapshot, init_test_tracing, log_lines_containing, shared_relay_map,
    wait_for_log_line, wait_for_slot_idle,
};
use crate::scripted_peer::{
    ScriptedControl, ScriptedRecv, ScriptedSend, bind_scripted_peer, open_scripted_session,
    read_scripted_control, read_scripted_control_within, send_scripted_control,
};
use iroh::endpoint::Connection;
use iroh::{Endpoint, SecretKey};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};
use tokio::time::{Instant, sleep};

/// The callee's window for an offer and for an answer the user already gave to
/// one (`HELLO_TIMEOUT` in `internal.rs`).
const CALLEE_OFFER_WINDOW: Duration = Duration::from_secs(10);

/// Offers the callee remembers per peer (`INCOMING_OFFERS_PER_PEER` in
/// `directory/continuity.rs`): one more pushes the oldest record out.
const OFFERS_REMEMBERED_PER_PEER: usize = 4;

/// The offer the user accepts and the caller then withdraws.
const OFFER_A: u64 = 0x5ec_a11d_0000_0001;

/// Offers the caller only withdraws, never offering them: each adds a record to
/// the callee's registry.
const LATER_WITHDRAWALS: [u64; OFFERS_REMEMBERED_PER_PEER] = [
    0x5ec_a11d_0000_0002,
    0x5ec_a11d_0000_0003,
    0x5ec_a11d_0000_0004,
    0x5ec_a11d_0000_0005,
];

/// A fresh offer after the replay, to show the session still serves new calls.
const OFFER_F: u64 = 0x5ec_a11d_0000_0006;

type Harness = ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>;

fn mock_host() -> MockAudioHost<MockAudioInput, MockAudioOutput> {
    MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    )
}

/// A real callee whose only saved contact is a scripted caller with one open
/// session to it.
struct ScriptedCaller {
    callee: Harness,
    states: Arc<Mutex<Vec<CallState>>>,
    accept_probe: PendingAcceptProbe,
    peer: String,
    endpoint: Endpoint,
    connection: Connection,
    send: ScriptedSend,
    recv: ScriptedRecv,
}

impl ScriptedCaller {
    async fn new() -> Self {
        let relay_map = shared_relay_map();
        let key_callee = SecretKey::generate();
        let callee_peer = key_callee.public();
        let key_caller = SecretKey::generate();
        let caller =
            Contact::new("Søren Kierkegård".into(), key_caller.public().to_string()).unwrap();
        let states = Arc::new(Mutex::new(Vec::new()));
        let accept_probe = PendingAcceptProbe::default();
        let callee = build_client_with_accept_probe(
            relay_map,
            key_callee,
            vec![caller.clone()],
            &CodecConfig::new(true, true, 5.0),
            mock_host(),
            states.clone(),
            accept_probe.clone(),
        )
        .await;
        let endpoint = bind_scripted_peer(relay_map, key_caller).await;
        let (connection, send, recv) = open_scripted_session(&endpoint, callee_peer).await;
        callee
            .session_status_probe
            .wait_for(
                caller.get_peer_id().as_bytes(),
                SessionStatus::Connected {
                    relayed: false,
                    remote_address: String::new(),
                },
            )
            .await;
        Self {
            callee,
            states,
            accept_probe,
            peer: caller.get_peer_id().to_string(),
            endpoint,
            connection,
            send,
            recv,
        }
    }

    fn slot(&self) -> CallSlotState {
        self.callee
            .telepathy
            .call_slot()
            .snapshot()
            .expect("call slot snapshot")
            .state
    }

    /// Polls until the call slot holds `state` or `within` elapses.
    async fn slot_reaches(&self, state: CallSlotState, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        loop {
            if self.slot() == state {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            sleep(Duration::from_millis(25)).await;
        }
    }

    /// The caller offers A, the user accepts it and the call becomes active.
    /// Returns when the user answered.
    async fn accept_offer_a(&mut self) -> Instant {
        send_scripted_control(&mut self.send, ScriptedControl::hello(OFFER_A)).await;
        self.accept_probe.wait_opened().await;
        let accepted_at = Instant::now();
        self.accept_probe.accept();
        self.accept_probe.wait_accepted().await;
        let answer = read_scripted_control(&mut self.recv).await;
        assert_eq!(
            answer,
            ScriptedControl::hello_ack(OFFER_A),
            "precondition: the user's acceptance answers offer {OFFER_A:#x} once"
        );
        let active = self
            .slot_reaches(CallSlotState::ActiveDirect, Duration::from_secs(5))
            .await;
        assert!(active, "precondition: the accepted call becomes active");
        accepted_at
    }

    /// The caller withdraws A while the call is active: the call ends as a
    /// remote hang-up and the slot is idle again.
    async fn withdraw_offer_a(&mut self) {
        send_scripted_control(
            &mut self.send,
            ScriptedControl::Withdraw { offer_id: OFFER_A },
        )
        .await;
        wait_for_log_line(
            &["call_offer_withdrawn", &self.peer],
            "the active call reads the withdrawal of its offer",
        )
        .await;
        wait_for_slot_idle(&self.callee, &self.peer).await;
        let ended_remote = call_state_snapshot(&self.states)
            .into_iter()
            .any(|state| matches!(state, CallState::CallEnded(_, true)));
        assert!(
            ended_remote,
            "precondition: the withdrawal ends the call as a remote hang-up; call states {:?}",
            call_state_snapshot(&self.states)
        );
    }

    /// Replays `Hello(A)` and follows it with the fresh offer F.
    async fn replay_offer_a_then_offer_f(&mut self) -> Replay {
        send_scripted_control(&mut self.send, ScriptedControl::hello(OFFER_A)).await;
        send_scripted_control(&mut self.send, ScriptedControl::hello(OFFER_F)).await;
        // A callee that reuses the recorded answer writes a second HelloAck at
        // once; one that discards the replay writes nothing and prompts for F.
        let answer = read_scripted_control_within(&mut self.recv, Duration::from_secs(3)).await;
        let active_again = self
            .slot_reaches(CallSlotState::ActiveDirect, Duration::from_secs(2))
            .await;
        Replay {
            answer,
            transferred: !log_lines_containing(&["accepted_answer_transferred", &self.peer])
                .is_empty(),
            discarded: !log_lines_containing(&["incoming_offer_withdrawn_discarded", &self.peer])
                .is_empty(),
            f_unexpected: !log_lines_containing(&["call_controller_unexpected_message", "Hello"])
                .is_empty(),
            prompts: self.accept_probe.opened.load(Relaxed),
            active_again,
            slot: self.slot(),
        }
    }

    async fn shut_down(self) {
        self.callee.telepathy.shutdown().await;
        self.connection.close(0u32.into(), b"test done");
        self.endpoint.close().await;
    }
}

/// What the callee did with the replayed offer and with the fresh offer F
/// queued behind it.
#[derive(Debug)]
struct Replay {
    /// The next answer on the wire after the replay, if any.
    answer: Option<ScriptedControl>,
    /// The callee reused the answer recorded before the withdrawal.
    transferred: bool,
    /// The callee discarded the replay as a withdrawn offer.
    discarded: bool,
    /// The fresh offer reached an active call controller, which has no use
    /// for a `Hello`.
    f_unexpected: bool,
    /// Accept prompts opened in total: one for offer A, plus one for F when
    /// the replay was discarded.
    prompts: usize,
    /// The call became active again after the withdrawal.
    active_again: bool,
    slot: CallSlotState,
}

/// Asserts the security property: nothing answers the replayed offer without the
/// user. A callee that forgot the offer may ask the user about it again.
/// `context` names what preceded the replay.
fn assert_replay_stays_withdrawn(replay: &Replay, replayed_after: Duration, context: &str) {
    assert!(
        replayed_after < CALLEE_OFFER_WINDOW,
        "precondition: the replay must land inside the {CALLEE_OFFER_WINDOW:?} accepted-answer \
         window, or the recorded answer has expired on its own; it landed {replayed_after:?} \
         after the user accepted ({context})"
    );
    assert!(
        replay.answer.is_none(),
        "the callee answered the replayed, withdrawn offer {OFFER_A:#x} with {:?}, reusing the \
         acceptance the user gave before the withdrawal ({context}); call slot {:?}, {} prompts",
        replay.answer,
        replay.slot,
        replay.prompts
    );
    assert!(
        !replay.transferred,
        "the callee took the answer recorded before the withdrawal ({context})"
    );
    assert!(
        !replay.active_again && replay.slot != CallSlotState::ActiveDirect,
        "the withdrawn offer became an active call again ({context}); call slot {:?}",
        replay.slot
    );
    assert!(
        !replay.f_unexpected,
        "the fresh offer {OFFER_F:#x} reached the revived call's controller as unexpected \
         ({context})"
    );
}

/// The callee must not reuse the answer to an offer the caller withdrew, even
/// once later withdrawals have pushed that offer's record out of the registry.
///
/// Fingerprint: `session.negotiation:withdrawn-accepted-offer-tombstone-eviction`.
#[tokio::test(flavor = "multi_thread")]
async fn sec_withdrawn_accepted_offer_cannot_revive_after_registry_eviction() {
    init_test_tracing();
    let mut fixture = ScriptedCaller::new().await;

    let accepted_at = fixture.accept_offer_a().await;
    fixture.withdraw_offer_a().await;

    // One withdrawal per registry slot the callee keeps for the caller: the
    // last one pushes offer A's record, its withdrawn flag included, out.
    for offer_id in LATER_WITHDRAWALS {
        send_scripted_control(&mut fixture.send, ScriptedControl::Withdraw { offer_id }).await;
    }
    let replayed_after = accepted_at.elapsed();
    let replay = fixture.replay_offer_a_then_offer_f().await;
    fixture.shut_down().await;

    assert_replay_stays_withdrawn(
        &replay,
        replayed_after,
        "after four later withdrawals evicted its record",
    );
}

/// Control for the test above: with its record still in the registry, the
/// replayed offer is discarded as withdrawn.
#[tokio::test(flavor = "multi_thread")]
async fn sec_withdrawn_accepted_offer_replay_discarded_without_eviction() {
    init_test_tracing();
    let mut fixture = ScriptedCaller::new().await;

    let accepted_at = fixture.accept_offer_a().await;
    fixture.withdraw_offer_a().await;

    let replayed_after = accepted_at.elapsed();
    let replay = fixture.replay_offer_a_then_offer_f().await;
    fixture.shut_down().await;

    assert_replay_stays_withdrawn(&replay, replayed_after, "with its record still registered");
    assert!(
        replay.discarded,
        "a withdrawn offer the callee still remembers must be discarded without a prompt"
    );
    assert_eq!(
        replay.prompts, 2,
        "exactly the fresh offer {OFFER_F:#x} must open a new prompt"
    );
    assert_eq!(
        replay.slot,
        CallSlotState::PendingIncoming,
        "the fresh offer {OFFER_F:#x} keeps its open prompt"
    );
}
