//! What a user's acceptance of a call offer is good for. It answers that one offer,
//! on the session it was given on or on one that replaced it, while the frontend
//! still shows the call. Anything later asks the user again.
//!
//! The caller is scripted, because the app never repeats an offer id or reports a
//! lost session it still has.

use crate::common::{
    ClientHarness, DEFAULT_SAMPLE_RATE, PendingAcceptProbe, build_client_with_accept_probe,
    call_state_snapshot, init_test_tracing, log_lines_containing, shared_relay_map,
    wait_for_log_line,
};
use crate::scripted_peer::{
    ScriptedControl, ScriptedRecv, ScriptedRejectReason, ScriptedSend, bind_scripted_peer,
    open_scripted_session, read_scripted_control, read_scripted_control_within,
    send_scripted_control,
};
use iroh::endpoint::Connection;
use iroh::{Endpoint, PublicKey, SecretKey};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};
use tokio::time::{Instant, sleep};

/// How long an acceptance can be carried to a replacement session
/// (`HELLO_TIMEOUT` in `internal.rs`).
const ACCEPTANCE_WINDOW: Duration = Duration::from_secs(10);

/// Offers the callee remembers per peer (`INCOMING_OFFERS_PER_PEER` in
/// `directory/continuity.rs`).
const OFFERS_REMEMBERED_PER_PEER: u64 = 4;

/// Tags of `GoodbyeReason`.
const SESSION_STOPPED: u32 = 0;
const HUNG_UP: u32 = 3;
const SESSION_REPLACED: u32 = 4;

/// The offer the user accepts.
const OFFER: u64 = 0x5eca_11d0_0000_0001;

/// How long the callee pauses a contact's prompts after the first decline
/// (`FIRST_PAUSE_MS` in `directory/prompt_limit.rs`), and a little more.
const FIRST_PROMPT_PAUSE: Duration = Duration::from_millis(2_200);

/// Bound on anything the callee does without waiting for a timer.
const PROMPTLY: Duration = Duration::from_secs(5);

type Harness = ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>;

/// A real callee and a scripted caller, its only contact, with one session open.
struct ScriptedCall {
    callee: Harness,
    callee_id: PublicKey,
    caller: Contact,
    states: Arc<Mutex<Vec<CallState>>>,
    prompts: PendingAcceptProbe,
    endpoint: Endpoint,
    connections: Vec<Connection>,
    send: ScriptedSend,
    recv: ScriptedRecv,
    accepted_at: Instant,
}

impl ScriptedCall {
    /// The caller offers `OFFER`, the user accepts it and the call becomes active.
    async fn accepted() -> Self {
        let mut call = Self::connected().await;
        call.send(ScriptedControl::hello(OFFER)).await;
        call.prompts.wait_opened().await;
        call.accept_prompt().await;
        call
    }

    /// The caller has a session with the callee and has not called yet.
    async fn connected() -> Self {
        init_test_tracing();
        let relay_map = shared_relay_map();
        // The caller sorts first, so a second connection from it replaces the first.
        let (caller_key, callee_key) = loop {
            let keys = (SecretKey::generate(), SecretKey::generate());
            if keys.0.public() < keys.1.public() {
                break keys;
            }
        };
        let callee_id = callee_key.public();
        let caller =
            Contact::new("Søren Kierkegård".into(), caller_key.public().to_string()).unwrap();
        let states = Arc::new(Mutex::new(Vec::new()));
        let prompts = PendingAcceptProbe::default();
        let callee = build_client_with_accept_probe(
            relay_map,
            callee_key,
            vec![caller.clone()],
            &CodecConfig::new(true, true, 5.0),
            MockAudioHost::new(
                MockAudioInput::default(),
                DEFAULT_SAMPLE_RATE,
                MockAudioOutput,
                DEFAULT_SAMPLE_RATE,
            ),
            states.clone(),
            prompts.clone(),
        )
        .await;
        let endpoint = bind_scripted_peer(relay_map, caller_key).await;
        let (connection, send, recv) = open_scripted_session(&endpoint, callee_id).await;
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
            callee_id,
            caller,
            states,
            prompts,
            endpoint,
            connections: vec![connection],
            send,
            recv,
            accepted_at: Instant::now(),
        }
    }

    async fn accept_prompt(&mut self) {
        self.prompts.accept();
        self.accepted_at = Instant::now();
        assert_eq!(
            read_scripted_control(&mut self.recv).await,
            ScriptedControl::hello_ack(OFFER),
            "precondition: the callee answers the offer the user accepted"
        );
        self.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
            .await;
    }

    async fn send(&mut self, message: ScriptedControl) {
        send_scripted_control(&mut self.send, message).await;
    }

    /// Tells the callee that the session under the call went away.
    async fn lose_session(&mut self, reason: u32) {
        self.send(ScriptedControl::Goodbye { reason }).await;
        self.wait_for_slot(CallSlotState::AwaitingRedrive, PROMPTLY)
            .await;
        assert_eq!(self.ends_heard(), 0, "the frontend still shows a held call");
    }

    /// Opens a second connection, which replaces the first on the callee.
    async fn replace_session(&mut self) {
        let caller = self.caller.get_peer_id();
        let before = self.callee.telepathy.session_id(&caller).await;
        let (connection, send, recv) = open_scripted_session(&self.endpoint, self.callee_id).await;
        self.connections.push(connection);
        self.send = send;
        self.recv = recv;
        let deadline = Instant::now() + PROMPTLY;
        while self.callee.telepathy.session_id(&caller).await == before {
            assert!(
                Instant::now() < deadline,
                "the new connection never replaced the session"
            );
            sleep(Duration::from_millis(10)).await;
        }
    }

    fn slot(&self) -> CallSlotState {
        self.callee.telepathy.call_slot().snapshot().unwrap().state
    }

    async fn wait_for_slot(&self, state: CallSlotState, within: Duration) {
        let deadline = Instant::now() + within;
        while self.slot() != state {
            assert!(
                Instant::now() < deadline,
                "the call slot must reach {state:?} within {within:?}; it is {:?}",
                self.slot()
            );
            sleep(Duration::from_millis(10)).await;
        }
    }

    fn prompts_opened(&self) -> usize {
        self.prompts.opened.load(Relaxed)
    }

    fn ends_heard(&self) -> usize {
        self.count(|state| matches!(state, CallState::CallEnded(..)))
    }

    fn count(&self, matches: impl Fn(&CallState) -> bool) -> usize {
        call_state_snapshot(&self.states)
            .iter()
            .filter(|state| matches(state))
            .count()
    }

    /// Waits for the frontend to hear exactly one end.
    async fn hears_one_end(&self) {
        let deadline = Instant::now() + PROMPTLY;
        while self.ends_heard() == 0 {
            assert!(
                Instant::now() < deadline,
                "the frontend must hear that the call ended"
            );
            sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(self.ends_heard(), 1);
    }

    /// Sends the accepted offer again and checks that the user is asked before the
    /// caller gets an answer.
    async fn replay_asks_again(&mut self) {
        assert!(
            self.accepted_at.elapsed() < ACCEPTANCE_WINDOW,
            "precondition: the replay must land while an acceptance could still be used"
        );
        let prompts = self.prompts_opened();
        self.send(ScriptedControl::hello(OFFER)).await;
        let answer = read_scripted_control_within(&mut self.recv, Duration::from_secs(1)).await;
        assert_eq!(
            answer, None,
            "the replayed offer must not be answered for the user"
        );
        assert_eq!(
            self.prompts_opened(),
            prompts + 1,
            "the replay must ask the user"
        );
        assert_eq!(self.slot(), CallSlotState::PendingIncoming);
    }

    async fn shut_down(self) {
        self.callee.telepathy.shutdown().await;
        self.endpoint.close().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replayed_offer_asks_again_after_the_caller_hung_up() {
    let mut call = ScriptedCall::accepted().await;
    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;

    call.replay_asks_again().await;

    call.shut_down().await;
}

/// A new session could carry an acceptance over, so ending the call must have
/// revoked it.
#[tokio::test(flavor = "multi_thread")]
async fn a_replayed_offer_asks_again_on_a_new_session_after_the_call_ended() {
    let mut call = ScriptedCall::accepted().await;
    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.replace_session().await;

    call.replay_asks_again().await;

    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn accepting_a_replayed_offer_does_not_answer_the_next_replay() {
    let mut call = ScriptedCall::accepted().await;
    for _ in 0..2 {
        call.callee.telepathy.end_call().await;
        assert_eq!(
            read_scripted_control(&mut call.recv).await,
            ScriptedControl::Goodbye { reason: HUNG_UP }
        );
        call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
        call.replay_asks_again().await;
        call.accept_prompt().await;
    }
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_withdrawn_offer_is_never_answered_even_after_the_callee_forgot_it() {
    for later_withdrawals in [0, OFFERS_REMEMBERED_PER_PEER] {
        let mut call = ScriptedCall::accepted().await;
        call.send(ScriptedControl::Withdraw { offer_id: OFFER })
            .await;
        call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
        // Each withdrawal takes one of the records the callee keeps for the caller.
        for later in 1..=later_withdrawals {
            call.send(ScriptedControl::Withdraw {
                offer_id: OFFER + later,
            })
            .await;
        }
        assert!(call.accepted_at.elapsed() < ACCEPTANCE_WINDOW);

        call.send(ScriptedControl::hello(OFFER)).await;
        let answer = read_scripted_control_within(&mut call.recv, Duration::from_secs(1)).await;

        assert_eq!(answer, None, "after {later_withdrawals} later withdrawals");
        assert_ne!(call.slot(), CallSlotState::ActiveDirect);
        if later_withdrawals == 0 {
            assert_eq!(
                call.prompts_opened(),
                1,
                "a remembered withdrawal needs no prompt"
            );
        }
        call.shut_down().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_moves_to_the_replacement_session_without_ending() {
    let mut call = ScriptedCall::accepted().await;
    call.lose_session(SESSION_REPLACED).await;
    call.replace_session().await;

    call.send(ScriptedControl::hello(OFFER)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER),
        "the re-driven offer is the call the user already accepted"
    );
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    assert_eq!(call.prompts_opened(), 1);
    assert_eq!(
        call.ends_heard(),
        0,
        "the frontend must keep showing the call"
    );
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replay_on_the_session_reported_lost_cannot_take_the_call_over() {
    let mut call = ScriptedCall::accepted().await;
    call.lose_session(SESSION_REPLACED).await;

    call.send(ScriptedControl::hello(OFFER)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Busy { offer_id: OFFER }
    );
    assert_eq!(
        call.prompts_opened(),
        1,
        "the frontend still shows the held call"
    );
    assert_eq!(call.slot(), CallSlotState::AwaitingRedrive);
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn hanging_up_a_held_call_revokes_the_acceptance_silently() {
    let mut call = ScriptedCall::accepted().await;
    call.lose_session(SESSION_STOPPED).await;

    call.callee.telepathy.end_call().await;

    assert_eq!(
        call.slot(),
        CallSlotState::Idle,
        "the slot is free when end_call returns"
    );
    call.replace_session().await;
    call.replay_asks_again().await;
    assert_eq!(
        call.ends_heard(),
        0,
        "the user ended the call and needs no notice"
    );
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_call_ends_once_when_the_caller_withdraws_it() {
    let mut call = ScriptedCall::accepted().await;
    call.lose_session(SESSION_STOPPED).await;

    call.send(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;

    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.hears_one_end().await;
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_call_ends_once_when_its_contact_is_removed() {
    let mut call = ScriptedCall::accepted().await;
    call.lose_session(SESSION_STOPPED).await;

    call.callee.telepathy.stop_session(&call.caller).await;

    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.hears_one_end().await;
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_call_ends_once_at_shutdown() {
    let mut call = ScriptedCall::accepted().await;
    call.lose_session(SESSION_STOPPED).await;

    call.callee.telepathy.shutdown().await;

    assert_eq!(call.slot(), CallSlotState::Idle);
    call.hears_one_end().await;
    call.endpoint.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_call_ends_once_when_nobody_redrives_it() {
    let mut call = ScriptedCall::accepted().await;
    call.lose_session(SESSION_STOPPED).await;

    wait_for_log_line(
        &["held_call_ended", &call.caller.get_peer_id().to_string()],
        "the held call ends when its acceptance expires",
    )
    .await;

    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.hears_one_end().await;
    assert!(
        log_lines_containing(&["accepted_answer_transferred"]).is_empty(),
        "nothing took the call over"
    );
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declined_contact_cannot_raise_the_next_prompt_at_once() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.callee.telepathy.end_call().await;
    let declined = |offer_id| ScriptedControl::Reject {
        offer_id,
        reason: ScriptedRejectReason::Declined,
    };
    assert_eq!(read_scripted_control(&mut call.recv).await, declined(OFFER));
    let declined_at = Instant::now();

    call.send(ScriptedControl::hello(OFFER + 1)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        declined(OFFER + 1)
    );
    assert_eq!(
        call.prompts_opened(),
        1,
        "the user must not be asked again yet"
    );
    assert_eq!(call.slot(), CallSlotState::Idle);

    tokio::time::sleep_until(declined_at + FIRST_PROMPT_PAUSE).await;
    call.send(ScriptedControl::hello(OFFER + 2)).await;
    call.prompts.wait_opened_count(2).await;
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn offers_withdrawn_at_wire_speed_open_only_a_few_prompts() {
    let mut call = ScriptedCall::connected().await;
    for offer_id in OFFER..OFFER + 20 {
        call.send(ScriptedControl::hello(offer_id)).await;
        call.send(ScriptedControl::Withdraw { offer_id }).await;
    }
    // The last offer is refused like the others, which shows all were handled.
    loop {
        if let ScriptedControl::Reject { offer_id, .. } =
            read_scripted_control(&mut call.recv).await
            && offer_id == OFFER + 19
        {
            break;
        }
    }

    assert_eq!(
        call.prompts_opened(),
        3,
        "a caller may give up on three prompts"
    );
    call.shut_down().await;
}
