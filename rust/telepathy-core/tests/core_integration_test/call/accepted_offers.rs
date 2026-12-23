//! What a user's acceptance of a call offer is good for. It answers that one offer,
//! on the session it was given on or on one that replaced it, while the frontend
//! still shows the call. Anything later asks the user again.
//!
//! Whoever releases the call reports its end, once, and never after the local user
//! hung up, whether the user accepted the call or placed it.
//!
//! The caller is scripted, because the app never repeats an offer id or reports a
//! lost session it still has.

use crate::common::{
    CallbackCapturingAudioHost, ClientHarness, DeviceSelectionOperation, DeviceSelectionProbe,
    InputSampleRateGate, MOCK_DEVICE_ID, OutputOpenGate, PendingAcceptProbe, STALE_INPUT_DEVICE_ID,
    StreamErrorProbe, build_client_with_accept_probe, call_state_snapshot, init_test_tracing,
    log_lines_containing, shared_relay_map, wait_for_log_line,
};
use crate::scripted_peer::{
    ScriptedControl, ScriptedRecv, ScriptedRejectReason, ScriptedSend, bind_scripted_peer,
    open_scripted_session, open_scripted_session_with, read_scripted_control,
    read_scripted_control_within, send_scripted_control,
};
use iroh::endpoint::Connection;
use iroh::{Endpoint, PublicKey, SecretKey};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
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

type Harness = ClientHarness<CallbackCapturingAudioHost>;

/// Two identities, the lower one first.
fn ordered_keys() -> (SecretKey, SecretKey) {
    let (first, second) = (SecretKey::generate(), SecretKey::generate());
    if first.public() < second.public() {
        (first, second)
    } else {
        (second, first)
    }
}

fn audio_host() -> CallbackCapturingAudioHost {
    CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
}

/// A real callee and a scripted caller, its only contact, with one session open.
struct ScriptedCall {
    callee: Harness,
    callee_id: PublicKey,
    caller: Contact,
    states: Arc<Mutex<Vec<CallState>>>,
    prompts: PendingAcceptProbe,
    endpoint: Endpoint,
    connection: Connection,
    send: ScriptedSend,
    recv: ScriptedRecv,
    devices: DeviceSelectionProbe,
    /// Sessions that a later one replaced. Dropping one would end it from this side.
    replaced: Vec<(Connection, ScriptedSend, ScriptedRecv)>,
    accepted_at: Instant,
}

impl ScriptedCall {
    /// The caller offers `OFFER`, the user accepts it and the call becomes active.
    async fn accepted() -> Self {
        Self::accepted_with(audio_host()).await
    }

    async fn accepted_with(host: CallbackCapturingAudioHost) -> Self {
        let mut call = Self::connected_with(host).await;
        call.send(ScriptedControl::hello(OFFER)).await;
        call.prompts.wait_opened().await;
        call.accept_prompt().await;
        call
    }

    /// The caller has a session with the callee and has not called yet.
    async fn connected() -> Self {
        Self::connected_with(audio_host()).await
    }

    /// The caller sorts first, so a second connection from it replaces the first.
    async fn connected_with(host: CallbackCapturingAudioHost) -> Self {
        let (caller_key, callee_key) = ordered_keys();
        Self::connected_as(caller_key, callee_key, host).await
    }

    /// The caller sorts last. A second connection from it waits behind the first, and
    /// the callee gives way when both sides call at once.
    async fn connected_sorting_last() -> Self {
        let (callee_key, caller_key) = ordered_keys();
        Self::connected_as(caller_key, callee_key, audio_host()).await
    }

    async fn connected_as(
        caller_key: SecretKey,
        callee_key: SecretKey,
        host: CallbackCapturingAudioHost,
    ) -> Self {
        init_test_tracing();
        let relay_map = shared_relay_map();
        let devices = host.device_selection_probe.clone();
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
            host,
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
            connection,
            send,
            recv,
            devices,
            replaced: Vec::new(),
            accepted_at: Instant::now(),
        }
    }

    /// The user accepts `OFFER` and the callee stays in device setup, before it answers
    /// the caller, until the returned gate is released.
    async fn setting_up() -> (Self, InputSampleRateGate) {
        let (mut call, gate) = Self::connected_with_setup_gate().await;
        call.use_input_device(MOCK_DEVICE_ID).await;
        call.send(ScriptedControl::hello(OFFER)).await;
        call.prompts.wait_opened().await;
        call.prompts.accept();
        call.accepted_at = Instant::now();
        call.wait_for_setup(MOCK_DEVICE_ID, 1).await;
        (call, gate)
    }

    /// Every device setup waits for the returned gate.
    async fn connected_with_setup_gate() -> (Self, InputSampleRateGate) {
        let gate = InputSampleRateGate::default();
        let host = audio_host().with_input_sample_rate_gate(gate.clone());
        (Self::connected_with(host).await, gate)
    }

    async fn use_input_device(&self, id: &str) {
        self.callee
            .telepathy
            .set_input_device(Some(id.to_string()))
            .await;
    }

    async fn wait_for_setup(&self, device: &str, count: usize) {
        self.devices
            .wait_for(DeviceSelectionOperation::InputSampleRate, device, count)
            .await;
    }

    /// The user calls the scripted peer, which reads the offer.
    async fn place_call(&mut self) -> u64 {
        self.callee
            .telepathy
            .start_call(&self.caller)
            .await
            .unwrap();
        self.read_offer().await
    }

    /// Reads the app's next offer, past what it still said about earlier calls.
    async fn read_offer(&mut self) -> u64 {
        loop {
            if let ScriptedControl::Hello { offer_id, .. } =
                read_scripted_control(&mut self.recv).await
            {
                return offer_id;
            }
        }
    }

    /// Checks that no microphone or speaker was opened.
    fn assert_no_audio_opened(&self) {
        let attempts = self.devices.snapshot();
        assert!(
            !attempts.iter().any(|(operation, _)| matches!(
                operation,
                DeviceSelectionOperation::OpenInput | DeviceSelectionOperation::OpenOutput
            )),
            "no audio may start: {attempts:?}"
        );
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
        self.replace_session_with(ScriptedControl::KeepAlive).await;
    }

    async fn replace_session_with(&mut self, first: ScriptedControl) {
        let caller = self.caller.get_peer_id();
        let before = self.callee.telepathy.session_id(&caller).await;
        let (connection, send, recv) =
            open_scripted_session_with(&self.endpoint, self.callee_id, first).await;
        self.replaced.push((
            std::mem::replace(&mut self.connection, connection),
            std::mem::replace(&mut self.send, send),
            std::mem::replace(&mut self.recv, recv),
        ));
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

    /// Hangs up while `release` lets the callee go on, and checks that the call is over
    /// when `end_call` returns.
    async fn hang_up_while(&self, release: impl FnOnce()) {
        // `join!` polls the hang-up first, so it lands before the callee goes on.
        let hung_up = tokio::time::timeout(PROMPTLY, async {
            tokio::join!(self.callee.telepathy.end_call(), async { release() })
        })
        .await;
        assert!(
            hung_up.is_ok(),
            "end_call must not run into its own timeout"
        );
        assert_eq!(
            self.slot(),
            CallSlotState::Idle,
            "the slot is free when end_call returns"
        );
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
    // The resumed call reports itself before it reads that the caller hung up.
    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    call.hears_one_end().await;
    assert_eq!(
        call.count(|state| matches!(state, CallState::Connected)),
        1,
        "the call the frontend shows did not connect again"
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

/// The callee was still opening its devices, so it had not answered the caller yet.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_accepted_on_a_replaced_session_waits_for_its_offer() {
    let (mut call, setup) = ScriptedCall::setting_up().await;
    call.replace_session().await;
    setup.release();
    call.wait_for_slot(CallSlotState::AwaitingRedrive, PROMPTLY)
        .await;

    call.send(ScriptedControl::hello(OFFER)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER)
    );
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    assert_eq!(call.prompts_opened(), 1);
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_accepted_on_a_lost_session_ends_once_when_nobody_redrives_it() {
    for replaced in [true, false] {
        let (mut call, setup) = ScriptedCall::setting_up().await;
        if replaced {
            call.replace_session().await;
        } else {
            // Closing the endpoint waits until the callee knows, so its answer fails.
            call.endpoint.close().await;
        }
        setup.release();
        call.wait_for_slot(CallSlotState::AwaitingRedrive, PROMPTLY)
            .await;
        assert_eq!(call.ends_heard(), 0);

        call.wait_for_slot(CallSlotState::Idle, ACCEPTANCE_WINDOW + PROMPTLY)
            .await;
        call.hears_one_end().await;
        call.shut_down().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_accepted_call_ends_once_when_its_contact_is_removed_during_setup() {
    let (call, setup) = ScriptedCall::setting_up().await;

    call.callee.telepathy.stop_session(&call.caller).await;
    setup.release();

    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.hears_one_end().await;
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_accepted_call_ends_once_at_shutdown_during_setup() {
    let (call, setup) = ScriptedCall::setting_up().await;

    tokio::join!(call.callee.telepathy.shutdown(), async {
        // The shutdown has drained the sessions once the caller's is gone.
        let caller = call.caller.get_peer_id();
        while call.callee.telepathy.session_id(&caller).await.is_some() {
            sleep(Duration::from_millis(10)).await;
        }
        setup.release();
    });

    assert_eq!(call.slot(), CallSlotState::Idle);
    call.hears_one_end().await;
    call.endpoint.close().await;
}

/// The frontend shows the accepted call, so it cannot show a prompt for another one.
#[tokio::test(flavor = "multi_thread")]
async fn another_offer_is_refused_while_the_accepted_call_still_connects() {
    let (mut call, setup) = ScriptedCall::setting_up().await;
    call.replace_session().await;

    call.send(ScriptedControl::hello(OFFER + 1)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Busy {
            offer_id: OFFER + 1
        }
    );
    setup.release();
    call.send(ScriptedControl::hello(OFFER)).await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER)
    );
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    assert_eq!(call.prompts_opened(), 1);
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

/// The controller has stopped listening and the call is not held yet.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_between_losing_the_session_and_the_hold_ends_the_call() {
    let closing = OutputOpenGate::default();
    let mut call =
        ScriptedCall::accepted_with(audio_host().with_input_close_gate(closing.clone())).await;
    call.send(ScriptedControl::Goodbye {
        reason: SESSION_REPLACED,
    })
    .await;
    let entered = closing.clone();
    tokio::task::spawn_blocking(move || entered.wait_until_entered())
        .await
        .unwrap();

    call.hang_up_while(|| closing.release()).await;

    call.replace_session().await;
    call.replay_asks_again().await;
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

/// The hang-up lands while no session with the caller listens for it: the old one is
/// still opening devices and the caller has not sent its offer on the new one.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_during_setup_on_a_replaced_session_ends_the_call() {
    let (mut call, setup) = ScriptedCall::setting_up().await;
    call.replace_session().await;

    call.hang_up_while(|| setup.release()).await;

    call.replay_asks_again().await;
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

/// Too long after the acceptance for the caller to send the offer again.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_lost_long_after_the_acceptance_ends_the_call_at_once() {
    for replaced in [true, false] {
        let mut call = ScriptedCall::accepted().await;
        tokio::time::sleep_until(call.accepted_at + ACCEPTANCE_WINDOW).await;
        if replaced {
            call.replace_session().await;
        } else {
            call.send(ScriptedControl::Goodbye {
                reason: SESSION_STOPPED,
            })
            .await;
        }

        call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
        call.hears_one_end().await;
        call.shut_down().await;
    }
}

/// Nothing sends the offer of a call again once its caller has connected.
#[tokio::test(flavor = "multi_thread")]
async fn a_caller_whose_active_session_is_replaced_hears_one_end() {
    let mut call = ScriptedCall::connected().await;
    let offer_id = call.place_call().await;
    call.send(ScriptedControl::hello_ack(offer_id)).await;
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;

    call.replace_session().await;

    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.hears_one_end().await;
    call.shut_down().await;
}

/// The user accepted shortly before the prompt expired. Every round would lose to the
/// passed deadline half the time if it still applied.
#[tokio::test(flavor = "multi_thread")]
async fn an_accepted_offer_outlives_the_deadline_of_its_prompt() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    let offered_at = Instant::now();
    call.prompts.wait_opened().await;
    tokio::time::sleep_until(offered_at + ACCEPTANCE_WINDOW - Duration::from_secs(2)).await;
    call.accept_prompt().await;
    call.lose_session(SESSION_REPLACED).await;
    tokio::time::sleep_until(offered_at + ACCEPTANCE_WINDOW + Duration::from_millis(100)).await;

    for _ in 0..10 {
        call.replace_session().await;
        call.send(ScriptedControl::hello(OFFER)).await;
        assert_eq!(
            read_scripted_control(&mut call.recv).await,
            ScriptedControl::hello_ack(OFFER)
        );
        call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
            .await;
        call.lose_session(SESSION_REPLACED).await;
    }
    assert_eq!(call.prompts_opened(), 1);
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replayed_offer_asks_again_after_the_call_setup_failed() {
    let mut call = ScriptedCall::connected().await;
    call.use_input_device(STALE_INPUT_DEVICE_ID).await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.prompts.accept();
    call.accepted_at = Instant::now();
    call.hears_one_end().await;
    assert_eq!(call.slot(), CallSlotState::Idle);
    call.use_input_device(MOCK_DEVICE_ID).await;
    // A new session could carry an acceptance over.
    call.replace_session().await;

    call.replay_asks_again().await;

    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paused_contact_can_still_join_the_room() {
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
    call.callee
        .telepathy
        .join_room(vec![call.caller.get_peer_id().to_string()])
        .await
        .unwrap();
    let ScriptedControl::Hello {
        offer_id,
        room_hash: room_hash @ Some(_),
        ..
    } = read_scripted_control(&mut call.recv).await
    else {
        panic!("the app offers the room to its member");
    };
    // The caller refuses that offer and makes its own.
    call.send(declined(offer_id)).await;
    let mut offer = ScriptedControl::hello(OFFER + 1);
    if let ScriptedControl::Hello {
        room_hash: offered, ..
    } = &mut offer
    {
        *offered = room_hash;
    }

    call.send(offer).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER + 1)
    );
    assert!(
        declined_at.elapsed() < FIRST_PROMPT_PAUSE,
        "precondition: the offer must arrive while the contact's prompts are paused"
    );
    assert_eq!(call.prompts_opened(), 1);
    call.shut_down().await;
}

/// The callee has not answered the caller yet, so the caller hears a decline and the
/// microphone never opens.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_during_setup_declines_the_accepted_offer() {
    let (mut call, setup) = ScriptedCall::setting_up().await;

    call.hang_up_while(|| setup.release()).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Reject {
            offer_id: OFFER,
            reason: ScriptedRejectReason::Declined,
        }
    );
    call.assert_no_audio_opened();
    assert_eq!(call.ends_heard(), 0);
    call.replay_asks_again().await;
    call.shut_down().await;
}

/// The new session has taken the accepted offer over when the user hangs up.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_during_setup_declines_the_offer_a_new_session_took_over() {
    let (mut call, setup) = ScriptedCall::setting_up().await;
    call.replace_session().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    wait_for_log_line(
        &[
            "accepted_answer_transferred",
            &call.caller.get_peer_id().to_string(),
        ],
        "the new session takes the accepted offer over",
    )
    .await;

    call.hang_up_while(|| setup.release()).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Reject {
            offer_id: OFFER,
            reason: ScriptedRejectReason::Declined,
        }
    );
    call.assert_no_audio_opened();
    assert_eq!(call.prompts_opened(), 1);
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

/// The callee keeps its session, so the caller's new one waits behind it and reads the
/// offer while the old call still holds the slot.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_moves_to_a_session_that_waited_behind_the_old_one() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.accept_prompt().await;
    let (_connection, mut send, mut recv) =
        open_scripted_session(&call.endpoint, call.callee_id).await;

    send_scripted_control(&mut send, ScriptedControl::hello(OFFER)).await;
    assert_eq!(
        read_scripted_control_within(&mut recv, Duration::from_millis(500)).await,
        None,
        "the user accepted this offer, so it waits for the old session to end"
    );
    call.connection.close(0u32.into(), b"path lost");

    assert_eq!(
        read_scripted_control(&mut recv).await,
        ScriptedControl::hello_ack(OFFER)
    );
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    assert_eq!(call.prompts_opened(), 1);
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

/// Both sides called at once and the callee gave way, so calling the peer was the user's
/// consent to its offer.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_both_sides_placed_moves_to_the_replacement_session() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    call.place_call().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER)
    );
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;

    call.connection.close(0u32.into(), b"path lost");
    call.wait_for_slot(CallSlotState::AwaitingRedrive, PROMPTLY)
        .await;
    call.replace_session().await;
    call.send(ScriptedControl::hello(OFFER)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER)
    );
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    assert_eq!(call.prompts_opened(), 0);
    assert_eq!(call.ends_heard(), 0);

    call.callee.telepathy.end_call().await;
    call.accepted_at = Instant::now();
    call.connection.close(0u32.into(), b"path lost");
    call.replace_session().await;
    call.replay_asks_again().await;
    call.shut_down().await;
}

/// The old session's setup fails after the new one has taken the call over.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_setup_on_a_replaced_session_leaves_the_call_to_the_new_one() {
    let (mut call, setup) = ScriptedCall::connected_with_setup_gate().await;
    call.use_input_device(MOCK_DEVICE_ID).await;
    call.callee
        .telepathy
        .start_call(&call.caller)
        .await
        .unwrap();
    call.wait_for_setup(MOCK_DEVICE_ID, 1).await;
    let old_session = call
        .callee
        .telepathy
        .session_id(&call.caller.get_peer_id())
        .await
        .unwrap();
    call.replace_session().await;

    setup.release_failing_one();
    wait_for_log_line(
        &["session_cleaned_up", &old_session.to_string()],
        "the replaced session ends after its setup failed",
    )
    .await;
    let offer_id = call.read_offer().await;
    call.send(ScriptedControl::hello_ack(offer_id)).await;

    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    assert_eq!(call.ends_heard(), 0, "the call is live on the new session");
    call.shut_down().await;
}

/// Checks that the user's own unanswered call ends once when `end` ends it.
async fn assert_unanswered_call_ends_once(end: impl AsyncFnOnce(&mut ScriptedCall, u64)) {
    let mut call = ScriptedCall::connected().await;
    let offer_id = call.place_call().await;

    end(&mut call, offer_id).await;

    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.hears_one_end().await;
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_call_ends_once_after_a_malformed_frame() {
    assert_unanswered_call_ends_once(async |call, _| {
        let unknown_message = tokio_util::bytes::Bytes::from_static(&[0xff; 4]);
        futures_util::SinkExt::send(&mut call.send, unknown_message)
            .await
            .unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_call_ends_once_after_an_invalid_answer() {
    assert_unanswered_call_ends_once(async |call, offer_id| {
        call.send(ScriptedControl::HelloAck {
            sample_rate: 0,
            codec_enabled: true,
            vbr: true,
            residual_bits: 5.0,
            offer_id,
        })
        .await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_call_ends_once_when_its_contact_is_removed() {
    assert_unanswered_call_ends_once(async |call, _| {
        call.callee.telepathy.stop_session(&call.caller).await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_call_ends_once_at_shutdown() {
    assert_unanswered_call_ends_once(async |call, _| {
        call.callee.telepathy.shutdown().await;
    })
    .await;
}

/// The new session finds the user's call and the peer's offer at the same time, and takes
/// either first. Whichever it is, the failed setup ends the call it was for.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_setup_for_a_crossed_offer_ends_the_users_own_call() {
    let mut call = ScriptedCall::connected().await;
    for round in 0..10 {
        call.use_input_device(MOCK_DEVICE_ID).await;
        let ends = call.ends_heard();
        call.place_call().await;
        call.use_input_device(STALE_INPUT_DEVICE_ID).await;

        call.replace_session_with(ScriptedControl::hello(OFFER + round))
            .await;

        let deadline = Instant::now() + PROMPTLY;
        while call.slot() == CallSlotState::PendingOutgoing || call.ends_heard() == ends {
            assert!(
                Instant::now() < deadline,
                "round {round}: nothing places or ends the call; {:?}, {} ends",
                call.slot(),
                call.ends_heard() - ends
            );
            sleep(Duration::from_millis(10)).await;
        }
        // The peer's offer rings when the user's call failed first.
        call.callee.telepathy.end_call().await;
        assert_eq!(call.slot(), CallSlotState::Idle);
        assert_eq!(call.ends_heard(), ends + 1);
    }
    call.shut_down().await;
}
