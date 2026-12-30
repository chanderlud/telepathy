//! An acceptance answers one offer, on the session it was given on or on one that
//! replaced it, while the frontend still shows the call. Whoever releases the call
//! reports its end once, and never after the local user hung up. The caller is scripted,
//! because the app never repeats an offer id or reports a lost session it still has.

use crate::common::{
    CallbackCapturingAudioHost, CallbackSpec, ClientHarness, DeviceSelectionOperation,
    DeviceSelectionProbe, InputSampleRateGate, MOCK_DEVICE_ID, ManagerLifecycle, OutputOpenGate,
    PendingAcceptProbe, STALE_INPUT_DEVICE_ID, StreamErrorProbe, build_client_with,
    call_state_snapshot, init_test_tracing, log_lines_containing, observe, room_leave_count,
    shared_relay_map, simulated_stream_error, wait_for_connected, wait_for_log_line,
    wait_for_log_line_count, wait_for_room_join_count, wait_for_room_leave_count,
};
use crate::scripted_peer::{
    ScriptedControl, ScriptedRecv, ScriptedRejectReason, ScriptedSend, bind_scripted_peer,
    open_scripted_session, open_scripted_session_with, read_scripted_control,
    read_scripted_control_within, send_scripted_control, write_without_pause,
};
use crate::signals::Gate;
use iroh::endpoint::Connection;
use iroh::{Endpoint, PublicKey, SecretKey};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact, ManagerState, SessionStatus};
use tokio::time::{Instant, sleep};

/// How long an acceptance can be carried to a replacement session
/// (`HELLO_TIMEOUT` in `internal.rs`).
const ACCEPTANCE_WINDOW: Duration = Duration::from_secs(10);

/// Offers the callee remembers per peer (`INCOMING_OFFERS_PER_PEER` in
/// `directory/continuity.rs`).
const OFFERS_REMEMBERED_PER_PEER: u64 = 16;

/// Tags of `GoodbyeReason`.
const SESSION_STOPPED: u32 = 0;
const HUNG_UP: u32 = 3;
const SESSION_REPLACED: u32 = 4;

/// The offer the user accepts.
const OFFER: u64 = 0x5eca_11d0_0000_0001;

/// How long the callee pauses a contact's prompts after the first decline
/// (`FIRST_PAUSE_MS` in `directory/prompt_limit.rs`), and a little more.
const FIRST_PROMPT_PAUSE: Duration = Duration::from_millis(2_200);

/// Size of an audio keepalive (`KEEP_ALIVE_PACKET_SIZE` in `media/connections.rs`).
const KEEP_ALIVE_PACKET_SIZE: usize = 5;

/// Bound on anything the callee does without waiting for a timer.
const PROMPTLY: Duration = Duration::from_secs(5);

type Harness = ClientHarness<CallbackCapturingAudioHost>;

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
        Self::connected_with_callbacks(caller_key, callee_key, host, CallbackSpec::default()).await
    }

    async fn connected_with_callbacks(
        caller_key: SecretKey,
        callee_key: SecretKey,
        host: CallbackCapturingAudioHost,
        callbacks: CallbackSpec,
    ) -> Self {
        init_test_tracing();
        let relay_map = shared_relay_map();
        let devices = host.device_selection_probe.clone();
        let callee_id = callee_key.public();
        let caller =
            Contact::new("Søren Kierkegård".into(), caller_key.public().to_string()).unwrap();
        let states = Arc::new(Mutex::new(Vec::new()));
        let prompts = PendingAcceptProbe::default();
        let callee = build_client_with(
            relay_map,
            callee_key,
            vec![caller.clone()],
            &CodecConfig::new(true, true, 5.0),
            host,
            states.clone(),
            CallbackSpec {
                accept_probe: Some(prompts.clone()),
                ..callbacks
            },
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
        self.accept_offer(OFFER).await;
    }

    async fn accept_offer(&mut self, offer_id: u64) {
        self.prompts.accept();
        self.accepted_at = Instant::now();
        assert_eq!(
            read_scripted_control(&mut self.recv).await,
            ScriptedControl::hello_ack(offer_id),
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

    /// Hangs up on `OFFER` over a connection that waits behind the first one, and says
    /// nothing else on it.
    async fn withdraw_on_a_waiting_connection(&mut self) {
        self.withdraw_waiting(OFFER).await;
    }

    async fn withdraw_waiting(&mut self, offer_id: u64) {
        let waiting = open_scripted_session_with(
            &self.endpoint,
            self.callee_id,
            ScriptedControl::Withdraw { offer_id },
        )
        .await;
        self.replaced.push(waiting);
        wait_for_log_line(
            &[
                "session_candidate_offer_withdrawn",
                &self.caller.get_peer_id().to_string(),
                &offer_id.to_string(),
            ],
            "the callee must read what a waiting connection says",
        )
        .await;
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
        self.callee.telepathy.call_slot().snapshot().state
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

impl ScriptedCall {
    fn room_joins(&self) -> usize {
        self.count(|state| matches!(state, CallState::RoomJoin(_)))
    }

    /// Checks that the frontend heard one thing: the peer is busy.
    fn assert_only_heard_busy(&self) {
        let states = call_state_snapshot(&self.states);
        assert!(
            matches!(
                states.as_slice(),
                [CallState::CallEnded(message, true)] if message == "Søren Kierkegård is busy"
            ),
            "the user must only hear that the peer is busy: {states:?}"
        );
    }

    /// Checks that for a moment the app says nothing but its room offer again, which
    /// the member that dials a room repeats for a member that has not joined.
    async fn assert_only_offers_its_room_again(&mut self) {
        let until = Instant::now() + Duration::from_millis(500);
        while let Some(message) = read_scripted_control_within(
            &mut self.recv,
            until.saturating_duration_since(Instant::now()),
        )
        .await
        {
            assert!(
                matches!(
                    message,
                    ScriptedControl::Hello {
                        room_hash: Some(_),
                        ..
                    }
                ),
                "the app must only offer its room again: {message:?}"
            );
        }
    }

    /// Checks that the app says nothing more for a moment.
    async fn assert_silent(&mut self) {
        assert_eq!(
            read_scripted_control_within(&mut self.recv, Duration::from_millis(500)).await,
            None
        );
    }
}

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

/// API-02: the user presses Accept just as the caller hangs up, then the caller calls
/// again. The late press must not count for either offer.
#[tokio::test(flavor = "multi_thread")]
async fn api_02_an_accept_after_the_caller_hung_up_is_refused() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    let telepathy = Arc::clone(&call.callee.telepathy);
    let prompt_id = telepathy.call_slot().snapshot().generation;
    call.send(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;
    call.prompts.wait_cancelled().await;

    assert!(!telepathy.answer_call(prompt_id, true));
    assert_eq!(call.slot(), CallSlotState::Idle);

    call.send(ScriptedControl::hello(OFFER + 1)).await;
    call.prompts.wait_opened_count(2).await;
    assert!(!telepathy.answer_call(prompt_id, true));
    assert_eq!(
        call.slot(),
        CallSlotState::PendingIncoming,
        "the second offer still waits for its own answer"
    );

    call.accept_offer(OFFER + 1).await;
    assert!(
        !telepathy.answer_call(prompt_id, false),
        "a late refusal must not end the call either"
    );
    assert_eq!(call.slot(), CallSlotState::ActiveDirect);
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
    // A hang-up that the resumed call reads while its devices open ends it unreported.
    wait_for_connected(&call.states, "the resumed call").await;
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
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.send(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;
    for offer_id in OFFER + 1..OFFER + 20 {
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

    let caller = call.caller.get_peer_id().to_string();
    let given_up = log_lines_containing(&["accept_prompt_offer_withdrawn", &caller]).len();
    assert_eq!(given_up, 3, "a caller may give up on three prompts");
    // One that is withdrawn before the frontend was asked never shows.
    assert!(call.prompts_opened() <= given_up);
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

/// The call on the replaced session takes longer to stop than the offer on the new
/// session waits for it.
#[tokio::test(flavor = "multi_thread")]
async fn an_offer_that_waits_too_long_for_the_replaced_sessions_call_hears_busy() {
    /// `SUPERSEDED_CALL_RELEASE_TIMEOUT` in `session/negotiation/incoming.rs`.
    const RELEASE_WAIT: Duration = Duration::from_secs(2);
    let closing = OutputOpenGate::default();
    let mut call =
        ScriptedCall::accepted_with(audio_host().with_input_close_gate(closing.clone())).await;
    call.replace_session().await;
    let entered = closing.clone();
    tokio::task::spawn_blocking(move || entered.wait_until_entered())
        .await
        .unwrap();

    call.send(ScriptedControl::hello(OFFER)).await;
    let offered = Instant::now();
    let answer = read_scripted_control_within(&mut call.recv, RELEASE_WAIT + PROMPTLY).await;
    let waited = offered.elapsed();
    closing.release();

    assert_eq!(answer, Some(ScriptedControl::Busy { offer_id: OFFER }));
    assert!(
        waited >= RELEASE_WAIT - Duration::from_millis(200),
        "the offer waits for the call before it hears busy: {waited:?}"
    );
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

/// The caller moved on to another offer without withdrawing the first one, as a caller
/// does whose negotiation failed.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_03_an_offer_that_follows_an_open_prompt_asks_the_user() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    let next_offer = OFFER + 1;
    call.send(ScriptedControl::hello(next_offer)).await;

    call.prompts.wait_cancelled().await;
    call.prompts.wait_opened_count(2).await;
    call.accept_offer(next_offer).await;
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

/// The caller's answers to an offer the user gave up arrive while the caller's own offer
/// rings. They say nothing about that offer.
#[tokio::test(flavor = "multi_thread")]
async fn late_answers_to_the_users_own_offer_leave_the_callers_prompt_open() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    let offer_id = OFFER + 1;
    let reason = ScriptedRejectReason::Declined;
    let late_answers = [
        ScriptedControl::Busy { offer_id },
        ScriptedControl::Reject { offer_id, reason },
        ScriptedControl::hello_ack(offer_id),
    ];
    for answer in late_answers.clone() {
        call.send(answer).await;
    }
    let closed = || call.prompts.cancelled.load(Relaxed) > 0;
    let read = || log_lines_containing(&["stale_offer_answer_ignored"]).len() >= late_answers.len();
    let deadline = Instant::now() + PROMPTLY;
    while !read() && !closed() && Instant::now() < deadline {
        sleep(Duration::from_millis(10)).await;
    }

    assert!(
        read() && !closed(),
        "the prompt closed or the answers were not read"
    );
    call.accept_offer(OFFER).await;
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

/// The callee reads something it cannot decode while the caller's offer rings, and stops
/// ringing. The caller still waits for its answer.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_14_a_prompt_that_closes_on_an_unreadable_message_answers_its_offer() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    let no_message_has_this_tag = tokio_util::bytes::Bytes::from_static(&[0xff; 4]);
    futures_util::SinkExt::send(&mut call.send, no_message_has_this_tag)
        .await
        .unwrap();
    call.prompts.wait_cancelled().await;

    let answer = read_scripted_control_within(&mut call.recv, Duration::from_secs(2)).await;
    let declined = ScriptedControl::Reject {
        offer_id: OFFER,
        reason: ScriptedRejectReason::Declined,
    };
    assert_eq!(answer, Some(declined));
    assert_eq!(call.slot(), CallSlotState::Idle);
    call.shut_down().await;
}

/// A caller that says goodbye while its offer rings waits for no answer. After a plain
/// goodbye the prompt closes, and after a lost session it waits for the offer to come
/// again.
#[tokio::test(flavor = "multi_thread")]
async fn a_goodbye_during_the_prompt_gets_no_answer() {
    for (reason, left) in [
        (HUNG_UP, CallSlotState::Idle),
        (SESSION_STOPPED, CallSlotState::PendingIncoming),
        (SESSION_REPLACED, CallSlotState::PendingIncoming),
    ] {
        let mut call = ScriptedCall::connected().await;
        call.send(ScriptedControl::hello(OFFER)).await;
        call.prompts.wait_opened().await;

        call.send(ScriptedControl::Goodbye { reason }).await;

        call.assert_silent().await;
        assert_eq!(call.slot(), left, "after a goodbye with reason {reason}");
        call.shut_down().await;
    }
}

/// The caller writes withdrawals of other offers without a pause, so the callee nearly
/// always has one to read while its user answers.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_05_an_accept_is_answered_while_the_caller_keeps_writing() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    let another_offer = ScriptedControl::Withdraw {
        offer_id: OFFER + 1,
    };
    let answer = tokio::select! {
        answer = async {
            sleep(Duration::from_millis(500)).await;
            call.prompts.accept();
            read_scripted_control_within(&mut call.recv, Duration::from_millis(1500)).await
        } => answer,
        () = write_without_pause(&mut call.send, another_offer) => {
            panic!("the callee closed the session")
        }
    };

    assert_eq!(answer, Some(ScriptedControl::hello_ack(OFFER)));
    call.shut_down().await;
}

/// The same while the app shuts down with the prompt open.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_05_a_shutdown_finishes_while_the_caller_keeps_writing() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    let another_offer = ScriptedControl::Busy {
        offer_id: OFFER + 1,
    };
    let shutdown = async {
        sleep(Duration::from_millis(500)).await;
        let started = Instant::now();
        call.callee.telepathy.shutdown().await;
        started.elapsed()
    };
    let (took, ()) = tokio::join!(shutdown, write_without_pause(&mut call.send, another_offer));

    assert!(
        took < Duration::from_millis(1500),
        "the shutdown waited {took:?} for the caller to pause"
    );
    call.endpoint.close().await;
}

/// The first session's setup keeps the device, so the session that takes the accepted
/// offer over waits for it until its own setup runs out of time.
#[tokio::test(flavor = "multi_thread")]
async fn a_setup_that_waits_too_long_ends_the_accepted_call_as_unanswered() {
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
    let taken_over = Instant::now();

    let answer = read_scripted_control_within(&mut call.recv, ACCEPTANCE_WINDOW + PROMPTLY).await;
    let answered_after = taken_over.elapsed();
    setup.release();
    assert_eq!(
        answer,
        Some(ScriptedControl::Reject {
            offer_id: OFFER,
            reason: ScriptedRejectReason::Unanswered,
        })
    );
    assert!(
        answered_after >= ACCEPTANCE_WINDOW - Duration::from_millis(500),
        "a setup without a prompt gets a whole offer window: {answered_after:?}"
    );
    call.hears_one_end().await;
    let states = call_state_snapshot(&call.states);
    assert!(
        matches!(
            states.as_slice(),
            [CallState::CallEnded(message, false)] if message == "The connection timed out"
        ),
        "the user hears that the call timed out: {states:?}"
    );
    assert_eq!(call.slot(), CallSlotState::Idle);
    call.assert_no_audio_opened();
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

/// The new session's setup still waits for the microphone when the user hangs up, so the
/// decline cannot wait for that setup either.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_while_the_new_sessions_setup_waits_declines_the_offer() {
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

    let (_, answer) = tokio::join!(
        call.callee.telepathy.end_call(),
        read_scripted_control_within(&mut call.recv, PROMPTLY)
    );
    setup.release();

    let declined = ScriptedControl::Reject {
        offer_id: OFFER,
        reason: ScriptedRejectReason::Declined,
    };
    assert_eq!(answer, Some(declined));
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

/// Starts an accepted call and waits for a second connection to buffer its offer.
async fn open_waiting_offer(call: &mut ScriptedCall) -> (Connection, ScriptedSend, ScriptedRecv) {
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.accept_prompt().await;
    let (connection, mut send, recv) = open_scripted_session(&call.endpoint, call.callee_id).await;
    send_scripted_control(&mut send, ScriptedControl::hello(OFFER)).await;
    wait_for_log_line(
        &[
            "session_candidate_message_buffered",
            &call.caller.get_peer_id().to_string(),
        ],
        "the waiting session reads the offer",
    )
    .await;
    (connection, send, recv)
}

/// Promotes the waiting connection after both the offer and Goodbye were buffered.
async fn promote_with_buffered_goodbye(
    call: &mut ScriptedCall,
    reason: u32,
) -> (Connection, ScriptedSend, ScriptedRecv) {
    let (connection, mut send, recv) = open_waiting_offer(call).await;
    send_scripted_control(&mut send, ScriptedControl::Goodbye { reason }).await;
    wait_for_log_line(
        &[
            "session_candidate_followup_buffered",
            &call.caller.get_peer_id().to_string(),
        ],
        "the waiting session reads the Goodbye before promotion",
    )
    .await;
    call.connection.close(0u32.into(), b"path lost");
    (connection, send, recv)
}

#[tokio::test(flavor = "multi_thread")]
async fn sess_04_a_hang_up_buffered_behind_a_redriven_offer_ends_the_call() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let (_connection, _send, mut recv) = promote_with_buffered_goodbye(&mut call, HUNG_UP).await;
    assert_eq!(
        read_scripted_control(&mut recv).await,
        ScriptedControl::hello_ack(OFFER),
        "precondition: the promoted session answers the offer the user accepted"
    );
    let promoted_at = Instant::now();

    while call.slot() != CallSlotState::Idle && promoted_at.elapsed() < Duration::from_secs(15) {
        sleep(Duration::from_millis(50)).await;
    }

    let slot = call.slot();
    let states = call_state_snapshot(&call.states);
    assert_eq!(
        slot,
        CallSlotState::Idle,
        "the caller hung up, so the call must end; states {states:?}"
    );
    call.shut_down().await;
}

/// SESS-04: the same with the goodbye of a caller whose own dial replaced the session. The
/// call must be held for the next session.
#[tokio::test(flavor = "multi_thread")]
async fn sess_04_a_replacement_goodbye_buffered_behind_an_offer_holds_the_call() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let (_connection, _send, mut recv) =
        promote_with_buffered_goodbye(&mut call, SESSION_REPLACED).await;
    assert_eq!(
        read_scripted_control(&mut recv).await,
        ScriptedControl::hello_ack(OFFER)
    );
    let promoted_session = call
        .callee
        .telepathy
        .session_id(&call.caller.get_peer_id())
        .await
        .expect("the promoted session answered the offer");
    wait_for_log_line(
        &["accepted_call_held", &promoted_session.to_string()],
        "the promoted session held the call because of the replacement Goodbye",
    )
    .await;
    assert_eq!(call.slot(), CallSlotState::AwaitingRedrive);
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sess_04_control_a_hang_up_after_promotion_ends_the_call() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let (_connection, mut send, mut recv) = open_waiting_offer(&mut call).await;
    call.connection.close(0u32.into(), b"path lost");
    assert_eq!(
        read_scripted_control(&mut recv).await,
        ScriptedControl::hello_ack(OFFER)
    );
    send_scripted_control(&mut send, ScriptedControl::Goodbye { reason: HUNG_UP }).await;
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.shut_down().await;
}

/// SESS-04, control: a real caller that hangs up on an unanswered offer sends a Withdraw,
/// which the waiting session does read behind the offer.
#[tokio::test(flavor = "multi_thread")]
async fn sess_04_control_a_buffered_withdrawal_is_not_skipped() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let (_connection, mut send, mut recv) = open_waiting_offer(&mut call).await;
    send_scripted_control(&mut send, ScriptedControl::Withdraw { offer_id: OFFER }).await;
    wait_for_log_line(
        &[
            "session_candidate_offer_withdrawn",
            &call.caller.get_peer_id().to_string(),
            &OFFER.to_string(),
        ],
        "the waiting session processes the Withdraw before promotion",
    )
    .await;
    call.connection.close(0u32.into(), b"path lost");
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.hears_one_end().await;
    assert_eq!(
        read_scripted_control_within(&mut recv, Duration::from_secs(1)).await,
        None
    );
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
    let used_session = call
        .callee
        .telepathy
        .session_id(&call.caller.get_peer_id())
        .await
        .expect("the call ended on a live session");
    // After hanging up, finish the stream and wait for the callee to retire it.
    // The next dial sorts last and would wait behind a session still being torn down.
    call.send
        .get_mut()
        .finish()
        .expect("finish the control stream");
    wait_for_log_line(
        &["session_cleaned_up", &used_session.to_string()],
        "the session that carried the hung-up call has retired",
    )
    .await;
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

/// The peer's offer for a room.
fn room_offer(room_hash: u64) -> ScriptedControl {
    ScriptedControl::Hello {
        ringtone: None,
        sample_rate: 48_000,
        codec_enabled: true,
        vbr: true,
        residual_bits: 5.0,
        room_hash: Some(room_hash),
        offer_id: OFFER,
    }
}

/// The peer's refusal of an offer for a room it is not in.
const fn not_in_room(offer_id: u64) -> ScriptedControl {
    ScriptedControl::Reject {
        offer_id,
        reason: ScriptedRejectReason::Declined,
    }
}

/// The user joins a room with the scripted peer. Returns the room hash and the offer id
/// the app sent, with the room negotiation waiting for the peer's answer.
async fn offer_room(call: &mut ScriptedCall) -> (u64, u64) {
    let members = vec![
        call.caller.get_peer_id().to_string(),
        call.callee_id.to_string(),
    ];
    call.callee.telepathy.join_room(members).await.unwrap();
    loop {
        if let ScriptedControl::Hello {
            room_hash: Some(room_hash),
            offer_id,
            ..
        } = read_scripted_control(&mut call.recv).await
        {
            return (room_hash, offer_id);
        }
    }
}

/// The room offer is refused like any offer for a room the user is not in. The contact is
/// in that room, so the user's call ends as busy at once, whether or not the contact
/// answers.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_a_direct_call_ends_as_busy_when_a_room_offer_crosses_it() {
    for mut call in [
        ScriptedCall::connected().await,
        ScriptedCall::connected_sorting_last().await,
    ] {
        let own_offer = call.place_call().await;

        call.send(room_offer(0x0bad_c0de)).await;

        assert_eq!(
            read_scripted_control(&mut call.recv).await,
            not_in_room(OFFER)
        );
        assert_eq!(
            read_scripted_control(&mut call.recv).await,
            ScriptedControl::Withdraw {
                offer_id: own_offer
            },
            "a contact that has left its room must not ring for the call"
        );
        // Releasing the slot and delivering the frontend event are separate steps.
        call.hears_one_end().await;
        assert_eq!(call.slot(), CallSlotState::Idle);
        call.assert_only_heard_busy();

        // A newer contact says Busy as well, which changes nothing.
        call.send(ScriptedControl::Busy {
            offer_id: own_offer,
        })
        .await;
        call.assert_silent().await;
        call.assert_only_heard_busy();
        call.assert_no_audio_opened();
        call.shut_down().await;
    }
}

/// Checks that the app gave up its own offer and then says nothing but that offer's room
/// again, which the member that dials a room repeats for a member that has not joined.
async fn assert_own_offer_ended(call: &mut ScriptedCall, own_offer: u64) {
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Withdraw {
            offer_id: own_offer
        },
        "the offer for the other call cannot be answered any more"
    );
    // A newer peer refuses the offer as well, which changes nothing.
    call.send(not_in_room(own_offer)).await;
    call.assert_only_offers_its_room_again().await;
}

/// SESS-03: the user is joining a room when a member calls directly. The caller hears
/// that the user is busy, as it would a moment later, and the user's room goes on.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_a_room_does_not_accept_a_crossing_direct_call() {
    for mut call in [
        ScriptedCall::connected().await,
        ScriptedCall::connected_sorting_last().await,
    ] {
        let (_, own_offer) = offer_room(&mut call).await;

        call.send(ScriptedControl::hello(OFFER)).await;

        assert_eq!(
            read_scripted_control(&mut call.recv).await,
            ScriptedControl::Busy { offer_id: OFFER }
        );
        assert_own_offer_ended(&mut call, own_offer).await;
        assert_eq!(call.slot(), CallSlotState::RoomCall);
        assert_eq!(call.room_joins(), 0);
        assert_eq!(call.prompts_opened(), 0);
        assert_eq!(call.ends_heard(), 0, "the user's room goes on");
        call.shut_down().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sess_03_a_room_does_not_admit_a_member_offering_another_room() {
    for mut call in [
        ScriptedCall::connected().await,
        ScriptedCall::connected_sorting_last().await,
    ] {
        let (room_hash, own_offer) = offer_room(&mut call).await;

        call.send(room_offer(room_hash ^ 1)).await;

        assert_eq!(
            read_scripted_control(&mut call.recv).await,
            not_in_room(OFFER)
        );
        assert_own_offer_ended(&mut call, own_offer).await;
        assert_eq!(call.slot(), CallSlotState::RoomCall);
        assert_eq!(call.room_joins(), 0);
        call.shut_down().await;
    }
}

/// SESS-03, control: two offers for the same room still join it, whichever side gives way.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_control_crossing_offers_for_the_same_room_join_it() {
    // The app sorts first and answers the peer's offer.
    let mut call = ScriptedCall::connected_sorting_last().await;
    let (room_hash, _) = offer_room(&mut call).await;
    call.send(room_offer(room_hash)).await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER)
    );
    call.shut_down().await;

    // The app sorts last and waits for the peer's answer to its own offer.
    let mut call = ScriptedCall::connected().await;
    let (room_hash, own_offer) = offer_room(&mut call).await;
    call.send(room_offer(room_hash)).await;
    call.assert_silent().await;
    call.send(ScriptedControl::hello_ack(own_offer)).await;
    call.assert_silent().await;
    assert_eq!(call.slot(), CallSlotState::RoomCall);
    call.shut_down().await;
}

/// A goodbye of the room's previous generation can come ahead of the member's answer, so
/// the room offer waits a moment for that answer before it gives the member up.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_offer_waits_for_the_answer_behind_a_goodbye() {
    let mut call = ScriptedCall::connected().await;
    let (_, own_offer) = offer_room(&mut call).await;
    let peer = call.caller.get_peer_id().to_string();

    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    // The answer is written a moment after the app has read the goodbye. No wait at all
    // would have ended by then, and the wait of half a second has not.
    wait_for_log_line(
        &["room_goodbye_during_negotiation_grace", &peer],
        "the app reads the goodbye",
    )
    .await;
    sleep(Duration::from_millis(50)).await;
    call.send(ScriptedControl::hello_ack(own_offer)).await;

    wait_for_room_join_count(&call.states, &peer, 1).await;
    call.shut_down().await;
}

/// No answer follows the goodbye, so the member is not in the room. The wait ends half a
/// second after the first goodbye, also while more of them arrive, and an answer that
/// comes after that joins nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_offer_gives_the_member_up_when_no_answer_follows_its_goodbye() {
    let mut call = ScriptedCall::connected().await;
    let (_, own_offer) = offer_room(&mut call).await;
    let peer = call.caller.get_peer_id().to_string();
    let gave_up = || !log_lines_containing(&["room_goodbye_grace_elapsed", &peer]).is_empty();
    // Each goodbye comes well inside the wait that the one before it would start.
    for _ in 0..10 {
        if gave_up() {
            break;
        }
        call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
            .await;
        sleep(Duration::from_millis(200)).await;
    }
    assert!(gave_up(), "more goodbyes must not extend the wait");

    call.send(ScriptedControl::hello_ack(own_offer)).await;

    wait_for_log_line(
        &["stale_offer_answer_ignored", &peer, &own_offer.to_string()],
        "the app reads the late answer",
    )
    .await;
    assert_eq!(call.room_joins(), 0, "the late answer joins nothing");
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sess_03_control_an_idle_session_declines_another_rooms_offer() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    call.send(room_offer(0x0bad_c0de)).await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        not_in_room(OFFER)
    );
    call.shut_down().await;
}

/// An app from before the crossing decision gives way to any crossing offer and accepts
/// it, then runs the call it meant itself. Here that is a room, whose leg must end too.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_an_older_app_in_a_room_cannot_accept_a_direct_call_into_it() {
    let mut call = ScriptedCall::connected().await;
    let own_offer = call.place_call().await;

    call.send(room_offer(0x0bad_c0de)).await;
    call.send(ScriptedControl::hello_ack(own_offer)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        not_in_room(OFFER)
    );
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Withdraw {
            offer_id: own_offer
        }
    );
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Goodbye { reason: HUNG_UP },
        "the older app leaves its room leg on a goodbye"
    );
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.hears_one_end().await;
    call.assert_only_heard_busy();
    call.assert_no_audio_opened();

    // The acceptance is answered once.
    call.send(ScriptedControl::hello_ack(own_offer)).await;
    call.assert_silent().await;
    call.shut_down().await;
}

/// SESS-03, an older app that calls directly and accepts the user's room offer on the
/// way: the user's room must not show it as a member, and its direct call is ended.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_an_older_app_calling_directly_cannot_accept_a_room_offer() {
    let mut call = ScriptedCall::connected().await;
    let (_, own_offer) = offer_room(&mut call).await;

    call.send(ScriptedControl::hello(OFFER)).await;
    call.send(ScriptedControl::hello_ack(own_offer)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Busy { offer_id: OFFER }
    );
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Withdraw {
            offer_id: own_offer
        },
        "the older app ends the call it runs on this offer when it is withdrawn"
    );
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Goodbye { reason: HUNG_UP }
    );
    call.assert_silent().await;
    assert_eq!(call.slot(), CallSlotState::RoomCall);
    assert_eq!(call.room_joins(), 0);
    assert_eq!(call.ends_heard(), 0, "the user's room goes on");
    call.shut_down().await;
}

/// SESS-03, an older app in another room that accepts the user's room offer on the way.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_an_older_app_in_another_room_cannot_accept_a_room_offer() {
    let mut call = ScriptedCall::connected().await;
    let (room_hash, own_offer) = offer_room(&mut call).await;

    call.send(room_offer(room_hash ^ 1)).await;
    call.send(ScriptedControl::hello_ack(own_offer)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        not_in_room(OFFER)
    );
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Withdraw {
            offer_id: own_offer
        }
    );
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Goodbye { reason: HUNG_UP },
        "the older app leaves its room leg on a goodbye"
    );
    call.assert_silent().await;
    assert_eq!(call.slot(), CallSlotState::RoomCall);
    assert_eq!(call.room_joins(), 0);
    call.shut_down().await;
}

/// SESS-03, an older app that sorts last: it ignores the user's direct call, which
/// crossed its room offer, and never answers it. The user's call does not wait for it.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_a_direct_call_does_not_wait_for_an_older_app_that_ignores_it() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let own_offer = call.place_call().await;
    let called_at = Instant::now();

    call.send(room_offer(0x0bad_c0de)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        not_in_room(OFFER)
    );
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Withdraw {
            offer_id: own_offer
        }
    );
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    assert!(
        called_at.elapsed() < Duration::from_secs(2),
        "the call must not ring on for its offer window"
    );
    call.hears_one_end().await;
    call.assert_only_heard_busy();
    call.assert_silent().await;
    call.shut_down().await;
}

/// The peer sorts first, so it gave way to the user's offer and dropped its own. The user
/// then accepts that dropped offer, and the peer's answer to the user's offer shows that
/// the peer is not in the call.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_a_call_ends_when_the_peer_gave_way_to_an_offer_the_user_withdrew() {
    let mut call = ScriptedCall::connected().await;
    let own_offer = call.place_call().await;
    call.callee.telepathy.end_call().await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Withdraw {
            offer_id: own_offer
        }
    );

    // The peer wrote both before it read the withdrawal.
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.accept_prompt().await;
    // The answer reaches the call that runs. `media/opening_devices.rs` has it arrive while
    // a device opens.
    wait_for_connected(&call.states, "the accepted call").await;
    call.send(ScriptedControl::hello_ack(own_offer)).await;

    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.hears_one_end().await;
    let states = call_state_snapshot(&call.states);
    assert!(
        matches!(
            states.as_slice(),
            [CallState::Connected, CallState::CallEnded(_, true)]
        ),
        "the user must hear that the call the peer is not in ended: {states:?}"
    );

    // The peer answers the acceptance of its dropped offer with a goodbye, which can
    // arrive during the user's next call.
    let next_offer = call.place_call().await;
    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    call.send(ScriptedControl::hello_ack(next_offer)).await;
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    call.shut_down().await;
}

/// The user sorts first, gave way to the peer's offer and dropped its own. The peer
/// withdrew its offer and then accepts the dropped one, so it shows a call that does not
/// exist.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_an_acceptance_of_an_offer_dropped_by_giving_way_is_answered_with_a_goodbye() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let own_offer = call.place_call().await;

    call.send(ScriptedControl::hello(OFFER)).await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER),
        "precondition: the user gives way and answers the peer's offer"
    );
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    call.send(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;

    call.send(ScriptedControl::hello_ack(own_offer)).await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Goodbye { reason: HUNG_UP }
    );
    call.hears_one_end().await;
    assert_eq!(call.slot(), CallSlotState::Idle);

    // The peer hung up on that call at the same moment, and its goodbye arrives during
    // the user's next call.
    let next_offer = call.place_call().await;
    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    call.send(ScriptedControl::hello_ack(next_offer)).await;
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    call.shut_down().await;
}

/// The same crossing, but the user calls again before the peer's acceptance of the
/// dropped offer arrives. The new call keeps ringing.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_an_acceptance_of_a_dropped_offer_gets_its_goodbye_during_the_next_call() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let dropped_offer = call.place_call().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER),
        "precondition: the user gives way and answers the peer's offer"
    );
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    call.send(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;

    let live_offer = call.place_call().await;
    call.send(ScriptedControl::hello_ack(dropped_offer)).await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Goodbye { reason: HUNG_UP }
    );
    assert_eq!(call.slot(), CallSlotState::PendingOutgoing);
    // The peer's own goodbye for the call that does not exist crosses that one.
    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    call.send(ScriptedControl::hello_ack(live_offer)).await;
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    call.shut_down().await;
}

/// Checks that the user's own call still rings and connects after the peer withdrew OFFER.
async fn assert_own_call_survives_withdrawal(call: &mut ScriptedCall, own_offer: u64) {
    call.send(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;
    call.assert_silent().await;
    let states = call_state_snapshot(&call.states);
    assert_eq!(
        call.slot(),
        CallSlotState::PendingOutgoing,
        "withdrawing the peer's offer must leave the user's own call ringing; {states:?}"
    );
    assert!(states.is_empty(), "{states:?}");
    call.send(ScriptedControl::hello_ack(own_offer)).await;
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
}

/// SESS-03: both users call at once, and the peer hangs up on its own offer before it
/// reads the user's. The app sorts last, so it keeps waiting for an answer to its offer.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_a_withdrawn_crossing_offer_leaves_the_users_own_call_ringing() {
    let mut call = ScriptedCall::connected().await;
    let own_offer = call.place_call().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    assert_own_call_survives_withdrawal(&mut call, own_offer).await;
    call.shut_down().await;
}

/// SESS-03: the user declines the peer's offer and calls back while the peer's withdrawal
/// of that offer is still on its way.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_a_late_withdrawal_leaves_the_call_back_ringing() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.callee.telepathy.end_call().await;
    let own_offer = call.place_call().await;
    assert_own_call_survives_withdrawal(&mut call, own_offer).await;
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sess_03_a_withdrawal_of_an_unknown_offer_leaves_the_users_own_call_ringing() {
    let mut call = ScriptedCall::connected().await;
    let own_offer = call.place_call().await;
    // The peer's offer ids are its own, so even the user's offer id names none of the
    // user's offers when the peer withdraws it.
    call.send(ScriptedControl::Withdraw {
        offer_id: own_offer,
    })
    .await;
    assert_own_call_survives_withdrawal(&mut call, own_offer).await;
    call.shut_down().await;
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
        // The app can still have the peer's offer to read, which must not cross the next call.
        let offer_id = OFFER + round;
        call.send(ScriptedControl::Withdraw { offer_id }).await;
        wait_for_log_line(
            &["ithdraw", &offer_id.to_string()],
            "the app has read all of this round",
        )
        .await;
        // An offer that rang only after the hang-up holds the slot until it is withdrawn.
        call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
        assert_eq!(call.ends_heard(), ends + 1);
    }
    call.shut_down().await;
}

/// CALL-01: the caller's own dial replaces the session under an open prompt, and the
/// caller hangs up before it sends the offer again.
#[tokio::test(flavor = "multi_thread")]
async fn call_01_an_offer_withdrawn_on_the_replacement_frees_the_slot() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    call.replace_session_with(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;

    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    assert_eq!(call.prompts_opened(), 1);
    assert_eq!(call.ends_heard(), 0, "the user never answered this call");
    call.place_call().await;
    call.shut_down().await;
}

/// CALL-01, control: the same withdrawal on the session that holds the prompt.
#[tokio::test(flavor = "multi_thread")]
async fn call_01_control_an_offer_withdrawn_on_its_own_session_frees_the_slot() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    call.send(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;

    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.shut_down().await;
}

/// CALL-01: the same replacement, after which the caller never mentions the offer again.
#[tokio::test(flavor = "multi_thread")]
async fn call_01_an_offer_nobody_redrives_frees_the_slot_at_its_deadline() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    call.replace_session().await;

    call.wait_for_slot(CallSlotState::Idle, ACCEPTANCE_WINDOW + PROMPTLY)
        .await;
    assert_eq!(call.prompts_opened(), 1);
    assert_eq!(call.ends_heard(), 0, "the user never answered this call");
    call.shut_down().await;
}

/// The caller's own dial replaces the session under an open prompt, and the caller sends the
/// same offer again on the new one. The user is asked once and answers there.
#[tokio::test(flavor = "multi_thread")]
async fn an_open_prompt_moves_to_the_callers_replacement_session() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    call.replace_session().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    wait_for_log_line(
        &[
            "accept_prompt_transferred",
            &call.caller.get_peer_id().to_string(),
        ],
        "the new session takes the open prompt over",
    )
    .await;
    call.accept_prompt().await;

    assert_eq!(call.prompts_opened(), 1);
    assert_eq!(call.prompts.cancelled.load(Relaxed), 0);
    call.shut_down().await;
}

/// Nobody can tell the caller yet. The offer is refused without a prompt once it arrives,
/// also after the pause that follows a decline.
#[tokio::test(flavor = "multi_thread")]
async fn an_offer_declined_between_two_sessions_is_refused_when_it_arrives() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.replace_session().await;

    let started = Instant::now();
    call.callee.telepathy.end_call().await;
    assert_eq!(call.slot(), CallSlotState::Idle);
    assert!(started.elapsed() < Duration::from_secs(1));
    sleep(FIRST_PROMPT_PAUSE).await;
    call.send(ScriptedControl::hello(OFFER)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Reject {
            offer_id: OFFER,
            reason: ScriptedRejectReason::Declined,
        }
    );
    assert_eq!(call.prompts_opened(), 1);
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

/// The peer must hear nothing, because an older app that is dialing ends its own call on
/// a withdrawal it does not know.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_ended_before_its_offer_was_sent_says_nothing_to_the_peer() {
    let (mut call, setup) = ScriptedCall::connected_with_setup_gate().await;
    call.use_input_device(MOCK_DEVICE_ID).await;
    call.callee
        .telepathy
        .start_call(&call.caller)
        .await
        .unwrap();
    call.wait_for_setup(MOCK_DEVICE_ID, 1).await;

    call.callee.telepathy.end_call().await;
    setup.release();

    call.assert_silent().await;
    call.place_call().await;
    call.shut_down().await;
}

/// The user sorts first and would give way to the peer's offer, and would then be alone
/// in that call.
#[tokio::test(flavor = "multi_thread")]
async fn a_crossing_offer_withdrawn_on_another_connection_is_not_answered() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let own_offer = call.place_call().await;
    let (_connection, mut send, _recv) =
        open_scripted_session(&call.endpoint, call.callee_id).await;
    let peer = call.caller.get_peer_id().to_string();
    send_scripted_control(&mut send, ScriptedControl::hello(OFFER)).await;
    wait_for_log_line(
        &["session_candidate_message_buffered", &peer],
        "the waiting session reads the offer",
    )
    .await;
    send_scripted_control(&mut send, ScriptedControl::Withdraw { offer_id: OFFER }).await;
    wait_for_log_line(
        &["session_candidate_offer_withdrawn", &peer],
        "the waiting session reads the withdrawal",
    )
    .await;

    call.send(ScriptedControl::hello(OFFER)).await;

    call.assert_silent().await;
    assert_eq!(call.slot(), CallSlotState::PendingOutgoing);
    call.send(ScriptedControl::hello_ack(own_offer)).await;
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    call.shut_down().await;
}

/// The peer hangs up while the app already sets up the audio for its offer.
#[tokio::test(flavor = "multi_thread")]
async fn a_crossing_offer_withdrawn_during_the_setup_is_not_answered() {
    for round in 0..40 {
        let (callee_key, caller_key) = ordered_keys();
        let gate = InputSampleRateGate::default();
        gate.release();
        let host = audio_host().with_input_sample_rate_gate(gate.clone());
        let mut call = ScriptedCall::connected_as(caller_key, callee_key, host).await;
        call.use_input_device(MOCK_DEVICE_ID).await;
        call.place_call().await;

        // The peer's offer waits on a second connection, which takes over with the user's
        // call. It finds both and takes either first.
        let (second, second_send, second_recv) = open_scripted_session_with(
            &call.endpoint,
            call.callee_id,
            ScriptedControl::hello(OFFER),
        )
        .await;
        let peer = call.caller.get_peer_id().to_string();
        wait_for_log_line(
            &["session_candidate_message_buffered", &peer],
            "the second connection waits with the offer",
        )
        .await;
        gate.hold();
        let first = std::mem::replace(&mut call.connection, second);
        call.send = second_send;
        call.recv = second_recv;
        first.close(0_u32.into(), b"the caller moved");
        call.wait_for_setup(MOCK_DEVICE_ID, 2).await;
        let offer = OFFER.to_string();
        let read = log_lines_containing(&["session_message_received", &peer, &offer]);
        let took_the_offer = !read.is_empty();

        call.withdraw_on_a_waiting_connection().await;
        gate.release();

        let next = read_scripted_control(&mut call.recv).await;
        let ScriptedControl::Hello { offer_id: own, .. } = next else {
            panic!("round {round}: the user's call must go on with its own offer: {next:?}");
        };
        call.send(ScriptedControl::hello_ack(own)).await;
        call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
            .await;
        call.shut_down().await;
        if took_the_offer {
            return;
        }
    }
    panic!("no round took the peer's offer first");
}

/// The microphone disappears, so the replacement cannot place the call again. The peer
/// still has the offer from the first session.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_the_replacement_cannot_place_again_is_withdrawn() {
    let mut call = ScriptedCall::connected().await;
    let offer_id = call.place_call().await;
    call.use_input_device(STALE_INPUT_DEVICE_ID).await;

    call.replace_session().await;

    call.hears_one_end().await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Withdraw { offer_id }
    );
    call.shut_down().await;
}

/// The microphone fails during a call, so the app ends the call with a goodbye that says
/// so, which the peer has read.
async fn call_ended_by_a_failed_microphone() -> ScriptedCall {
    /// `GoodbyeReason::AudioDeviceError`.
    const DEVICE_FAILED: u32 = 1;
    let microphone = StreamErrorProbe::new();
    let host = CallbackCapturingAudioHost::new(microphone.clone(), StreamErrorProbe::new());
    let mut call = ScriptedCall::accepted_with(host).await;
    let opened = Instant::now() + PROMPTLY;
    while !microphone.captured() {
        assert!(Instant::now() < opened, "the call opens the microphone");
        sleep(Duration::from_millis(10)).await;
    }

    microphone.trigger(simulated_stream_error("the microphone was unplugged"));
    let device_failed = ScriptedControl::Goodbye {
        reason: DEVICE_FAILED,
    };
    assert_eq!(read_scripted_control(&mut call.recv).await, device_failed);
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call
}

/// The callee has answered when its speaker cannot be opened. The caller is in the call,
/// so it hears a goodbye with the reason, and the user hears of the failure once.
#[tokio::test(flavor = "multi_thread")]
async fn a_callee_whose_speaker_fails_after_its_answer_says_goodbye_with_the_reason() {
    /// `GoodbyeReason::AudioDeviceError`.
    const DEVICE_FAILED: u32 = 1;
    let host = audio_host();
    let speaker_fails = Arc::clone(&host.fail_output_synchronously);
    speaker_fails.store(true, Relaxed);
    let mut call = ScriptedCall::connected_with(host).await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;

    call.prompts.accept();

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER)
    );
    let device_failed = ScriptedControl::Goodbye {
        reason: DEVICE_FAILED,
    };
    assert_eq!(read_scripted_control(&mut call.recv).await, device_failed);
    call.hears_one_end().await;
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    // The session goes on, and the next offer asks the user again.
    speaker_fails.store(false, Relaxed);
    call.send(ScriptedControl::hello(OFFER + 1)).await;
    call.prompts.wait_opened_count(2).await;
    call.shut_down().await;
}

/// The peer hung up in the moment the app ended the call over its microphone, and the
/// peer's goodbye arrives during the user's next call.
#[tokio::test(flavor = "multi_thread")]
async fn a_goodbye_that_crosses_a_device_failure_leaves_the_next_call_ringing() {
    let mut call = call_ended_by_a_failed_microphone().await;
    let next_offer = call.place_call().await;
    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    call.send(ScriptedControl::hello_ack(next_offer)).await;
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    call.shut_down().await;
}

/// The peer called again at once and took the app's goodbye for the answer to its new
/// offer. It gives that offer up with a withdrawal, while the app still asks the user.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_a_prompt_closes_when_the_caller_gives_up_after_the_apps_goodbye() {
    const NEXT_OFFER: u64 = OFFER + 1;
    let mut call = call_ended_by_a_failed_microphone().await;
    call.send(ScriptedControl::hello(NEXT_OFFER)).await;
    call.prompts.wait_opened_count(2).await;

    call.send(ScriptedControl::Withdraw {
        offer_id: NEXT_OFFER,
    })
    .await;

    call.prompts.wait_cancelled().await;
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.assert_silent().await;
    assert_eq!(call.ends_heard(), 1, "only the first call ended");
    call.shut_down().await;
}

/// The callee answered the offer with a goodbye, because its microphone was gone. A
/// withdrawal of that offer, which a caller sends when it gives the offer up, finds
/// nothing to end and leaves the session as it was.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_22_a_withdrawal_after_the_callees_goodbye_changes_nothing() {
    /// `GoodbyeReason::AudioDeviceError`.
    const DEVICE_FAILED: u32 = 1;
    let mut call = ScriptedCall::connected().await;
    call.use_input_device(STALE_INPUT_DEVICE_ID).await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.prompts.accept();
    let device_failed = ScriptedControl::Goodbye {
        reason: DEVICE_FAILED,
    };
    assert_eq!(read_scripted_control(&mut call.recv).await, device_failed);
    call.hears_one_end().await;

    call.send(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;

    call.assert_silent().await;
    assert_eq!(call.ends_heard(), 1);
    assert_eq!(call.slot(), CallSlotState::Idle);
    call.use_input_device(MOCK_DEVICE_ID).await;
    call.send(ScriptedControl::hello(OFFER + 1)).await;
    call.prompts.wait_opened_count(2).await;
    call.shut_down().await;
}
/// The microphone is gone before any session sends the offer. The peer never heard of the
/// call, so it hears nothing of its end either.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_no_session_offered_is_not_withdrawn() {
    let mut call = ScriptedCall::connected().await;
    call.use_input_device(STALE_INPUT_DEVICE_ID).await;

    let caller = &call.callee.telepathy;
    caller.start_call(&call.caller).await.unwrap();

    call.hears_one_end().await;
    call.assert_silent().await;
    call.shut_down().await;
}

/// The same when the user hangs up while the replacement waits for the microphone. The peer
/// hears of it once.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_while_the_replacement_loses_the_microphone_is_sent_once() {
    let (caller_key, callee_key) = ordered_keys();
    let gate = InputSampleRateGate::default();
    gate.release();
    let host = audio_host().with_input_sample_rate_gate(gate.clone());
    let mut call = ScriptedCall::connected_as(caller_key, callee_key, host).await;
    call.use_input_device(MOCK_DEVICE_ID).await;
    let offer_id = call.place_call().await;
    gate.hold();
    call.replace_session().await;
    call.wait_for_setup(MOCK_DEVICE_ID, 2).await;

    call.callee.telepathy.end_call().await;
    gate.release_failing_one();

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Withdraw { offer_id }
    );
    call.assert_silent().await;
    call.shut_down().await;
}

/// No session learns whether the peer read the withdrawal, so each one sends it until the
/// peer's prompt has expired.
#[tokio::test(flavor = "multi_thread")]
async fn every_new_session_withdraws_an_offer_the_peer_may_still_ring_for() {
    let mut call = ScriptedCall::connected().await;
    let offer_id = call.place_call().await;
    call.callee.telepathy.end_call().await;
    let hung_up_at = Instant::now();
    let withdrawal = ScriptedControl::Withdraw { offer_id };
    assert_eq!(read_scripted_control(&mut call.recv).await, withdrawal);

    for session in 2..=5 {
        call.replace_session().await;
        assert_eq!(
            read_scripted_control(&mut call.recv).await,
            withdrawal,
            "session {session} tells the peer first"
        );
        call.assert_silent().await;
    }
    assert!(
        hung_up_at.elapsed() < ACCEPTANCE_WINDOW,
        "the peer still rings"
    );

    sleep(ACCEPTANCE_WINDOW.saturating_sub(hung_up_at.elapsed())).await;
    call.replace_session().await;
    call.assert_silent().await;
    assert_eq!(call.ends_heard(), 0, "the user knows of an own hang-up");
    call.shut_down().await;
}

/// The session never returns to its idle loop, so its last step must send the withdrawal.
/// Nothing observes when the negotiation ends, so a round in which it sent the withdrawal
/// itself is discarded.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_during_the_sessions_last_read_error_is_still_sent() {
    for _ in 0..20 {
        let gave_up = log_lines_containing(&["session_error_critical"]).len();
        let negotiation_sent_it =
            log_lines_containing(&["end_call_notified_waiting_hello_ack"]).len();
        let mut call = ScriptedCall::connected().await;
        let offer_id = call.place_call().await;

        // The app refuses this frame's length, which ends the session with a critical
        // error. The scripted writer would add a length of its own.
        call.send
            .get_mut()
            .write_all(&[0xff; 8])
            .await
            .expect("write a length the app refuses");
        sleep(Duration::from_millis(50)).await;
        call.callee.telepathy.end_call().await;

        wait_for_log_line_count(
            &["session_error_critical"],
            gave_up + 1,
            "the app gives up on the session",
        )
        .await;
        if log_lines_containing(&["end_call_notified_waiting_hello_ack"]).len()
            > negotiation_sent_it
        {
            call.shut_down().await;
            continue;
        }

        assert_eq!(call.slot(), CallSlotState::Idle);
        assert_eq!(
            read_until_the_stream_ends(&mut call.recv, PROMPTLY).await,
            Some(ScriptedControl::Withdraw { offer_id }),
            "the ending session still tells the peer"
        );
        assert_eq!(call.ends_heard(), 0, "the user knows of the own hang-up");
        call.shut_down().await;
        return;
    }
    panic!("the hang-up never landed in the moment the session gave up");
}

/// The next message the app sent other than a keepalive, or None once its stream has ended or
/// the time has passed.
async fn read_until_the_stream_ends(
    recv: &mut ScriptedRecv,
    within: Duration,
) -> Option<ScriptedControl> {
    use futures_util::StreamExt;
    use speedy::Readable;

    tokio::time::timeout(within, async {
        loop {
            let frame = recv.next().await?.ok()?;
            let control =
                ScriptedControl::read_from_buffer(&frame[..]).expect("decode a control message");
            if control == ScriptedControl::KeepAlive {
                continue;
            }
            return Some(control);
        }
    })
    .await
    .ok()
    .flatten()
}

/// The manager restarts twice. A hang-up between the two restarts still reaches the peer
/// after the second one.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_restart_repeats_a_hang_up_of_the_second_iteration() {
    let mut call = ScriptedCall::connected().await;
    let first = call.place_call().await;
    call.callee.telepathy.end_call().await;
    call.callee.telepathy.restart_manager().await.unwrap();

    let session = open_scripted_session(&call.endpoint, call.callee_id).await;
    (call.connection, call.send, call.recv) = session;
    let caller = call.caller.get_peer_id();
    let deadline = Instant::now() + PROMPTLY;
    while call.callee.telepathy.session_id(&caller).await.is_none() {
        assert!(Instant::now() < deadline, "the app has no session again");
        sleep(Duration::from_millis(10)).await;
    }
    let second = call.place_call().await;
    call.callee.telepathy.end_call().await;
    call.callee.telepathy.restart_manager().await.unwrap();

    let (_connection, _send, mut recv) =
        open_scripted_session(&call.endpoint, call.callee_id).await;
    // The peer can still ring for the first offer too, which is then withdrawn first.
    let mut told = read_scripted_control(&mut recv).await;
    if told == (ScriptedControl::Withdraw { offer_id: first }) {
        told = read_scripted_control(&mut recv).await;
    }
    assert_eq!(told, ScriptedControl::Withdraw { offer_id: second });
    call.shut_down().await;
}

/// A member that left and rejoined on its session has a later leg. When its connection
/// goes away, the session's leave and the end of the output task race to retire that leg.
#[tokio::test(flavor = "multi_thread")]
async fn the_later_leg_of_a_rejoined_member_is_retired_once_with_its_connection() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let (_, own_offer) = offer_room(&mut call).await;
    call.send(ScriptedControl::hello_ack(own_offer)).await;
    let peer = call.caller.get_peer_id().to_string();
    wait_for_room_join_count(&call.states, &peer, 1).await;
    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    wait_for_room_leave_count(&call.states, &peer, 1).await;
    let offer = call.read_offer().await;
    call.send(ScriptedControl::hello_ack(offer)).await;
    wait_for_room_join_count(&call.states, &peer, 2).await;

    call.connection.close(0_u32.into(), b"the member went");
    wait_for_room_leave_count(&call.states, &peer, 2).await;

    (call.connection, call.send, call.recv) =
        open_scripted_session(&call.endpoint, call.callee_id).await;
    let offer = call.read_offer().await;
    call.send(ScriptedControl::hello_ack(offer)).await;
    wait_for_room_join_count(&call.states, &peer, 3).await;
    assert_eq!(
        room_leave_count(&call_state_snapshot(&call.states), &peer),
        2
    );
    call.shut_down().await;
}

/// The user hangs up and saves new network settings, which restarts the manager. The peer may
/// not have read the withdrawal before its connection failed.
#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_manager_repeats_the_hang_up() {
    let mut call = ScriptedCall::connected().await;
    let offer_id = call.place_call().await;
    call.callee.telepathy.end_call().await;

    call.callee.telepathy.restart_manager().await.unwrap();
    let (_connection, _send, mut recv) =
        open_scripted_session(&call.endpoint, call.callee_id).await;

    assert_eq!(
        read_scripted_control(&mut recv).await,
        ScriptedControl::Withdraw { offer_id }
    );
    call.shut_down().await;
}

/// The user hangs up, saves new network settings and deletes the contact while the manager
/// restarts. A contact that is added again hears nothing of the earlier call.
#[tokio::test(flavor = "multi_thread")]
async fn a_contact_deleted_during_a_restart_hears_of_no_earlier_hang_up() {
    let (caller_key, callee_key) = ordered_keys();
    let restarting = Gate::default();
    let callbacks = CallbackSpec {
        lifecycle: ManagerLifecycle::Restartable,
        manager_state: Some(observe({
            let restarting = restarting.clone();
            let starts = AtomicUsize::new(0);
            move |state| {
                let restarts =
                    matches!(state, ManagerState::Starting) && starts.fetch_add(1, Relaxed) > 0;
                let restarting = restarting.clone();
                Box::pin(async move {
                    if restarts {
                        restarting.pass().await;
                    }
                })
            }
        })),
        ..Default::default()
    };
    let mut call =
        ScriptedCall::connected_with_callbacks(caller_key, callee_key, audio_host(), callbacks)
            .await;
    call.place_call().await;
    call.callee.telepathy.end_call().await;

    let delete_the_contact = async {
        restarting.wait_entered().await;
        call.callee.telepathy.stop_session(&call.caller).await;
        restarting.release();
    };
    let (restarted, ()) = tokio::join!(call.callee.telepathy.restart_manager(), delete_the_contact);
    restarted.unwrap();
    call.callee.telepathy.update_contact(&call.caller);
    let session = open_scripted_session(&call.endpoint, call.callee_id).await;
    (call.connection, call.send, call.recv) = session;

    call.assert_silent().await;
    call.shut_down().await;
}

/// The user hangs up and quits while a new session is about to place the call again. The peer
/// rings for the offer that the first session sent.
#[tokio::test(flavor = "multi_thread")]
async fn quitting_right_after_a_hang_up_still_tells_the_peer() {
    let (caller_key, callee_key) = ordered_keys();
    let gate = InputSampleRateGate::default();
    gate.release();
    let host = audio_host().with_input_sample_rate_gate(gate.clone());
    let mut call = ScriptedCall::connected_as(caller_key, callee_key, host).await;
    call.use_input_device(MOCK_DEVICE_ID).await;
    let offer_id = call.place_call().await;
    gate.hold();
    call.replace_session().await;
    call.wait_for_setup(MOCK_DEVICE_ID, 2).await;

    call.callee.telepathy.end_call().await;
    let peer = call.caller.get_peer_id();
    let release_once_stopped = async {
        while call.callee.telepathy.session_id(&peer).await.is_some() {
            sleep(Duration::from_millis(5)).await;
        }
        gate.release();
    };
    let ((), (), told) = tokio::join!(
        call.callee.telepathy.shutdown(),
        release_once_stopped,
        read_scripted_control(&mut call.recv),
    );

    assert_eq!(told, ScriptedControl::Withdraw { offer_id });
    call.endpoint.close().await;
}

/// The peer hung up on its offer before it sent anything else on its new connection. Its
/// offer then arrives on the old one, next to the user's own call.
#[tokio::test(flavor = "multi_thread")]
async fn an_offer_withdrawn_before_it_crosses_is_not_answered() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let own = call.place_call().await;
    call.withdraw_on_a_waiting_connection().await;

    call.send(ScriptedControl::hello(OFFER)).await;
    call.send(ScriptedControl::hello_ack(own)).await;

    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;
    call.assert_silent().await;
    assert_eq!(call.slot(), CallSlotState::ActiveDirect);
    assert_eq!(call.ends_heard(), 0, "the user's own call goes on");
    call.shut_down().await;
}

/// The caller hangs up on a new connection while the callee still sets up the call.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_on_a_waiting_connection_ends_the_setup() {
    let (callee_key, caller_key) = ordered_keys();
    let gate = InputSampleRateGate::default();
    let host = audio_host().with_input_sample_rate_gate(gate.clone());
    let mut call = ScriptedCall::connected_as(caller_key, callee_key, host).await;
    call.use_input_device(MOCK_DEVICE_ID).await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.prompts.accept();
    call.wait_for_setup(MOCK_DEVICE_ID, 1).await;

    call.withdraw_on_a_waiting_connection().await;
    gate.release();

    call.hears_one_end().await;
    call.assert_no_audio_opened();
    call.shut_down().await;
}

/// The caller hangs up on a new connection after the callee answered on the old one, which
/// stays open. The callee's speaker is still opening, or the call already runs.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_on_a_waiting_connection_ends_an_answered_call() {
    for running in [false, true] {
        let (callee_key, caller_key) = ordered_keys();
        let gate = OutputOpenGate::default();
        let host = audio_host().with_output_open_gate(gate.clone());
        let mut call = ScriptedCall::connected_as(caller_key, callee_key, host).await;
        call.send(ScriptedControl::hello(OFFER)).await;
        call.prompts.wait_opened().await;
        call.prompts.accept();
        let opening = gate.clone();
        tokio::task::spawn_blocking(move || opening.wait_until_entered())
            .await
            .unwrap();
        let connected =
            |call: &ScriptedCall| call.count(|state| matches!(state, CallState::Connected));
        if running {
            gate.release();
            let deadline = Instant::now() + PROMPTLY;
            while connected(&call) == 0 {
                assert!(Instant::now() < deadline, "the call must connect");
                sleep(Duration::from_millis(10)).await;
            }
        }

        call.withdraw_on_a_waiting_connection().await;

        // The call ends while its speaker still opens.
        call.hears_one_end().await;
        gate.release();
        call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
        assert_eq!(connected(&call), usize::from(running));
        if !running {
            let sent =
                tokio::time::timeout(Duration::from_millis(500), call.connection.read_datagram())
                    .await;
            assert!(
                sent.is_err(),
                "no sound may reach a caller that left: {sent:?}"
            );
        }
        call.shut_down().await;
    }
}

/// A withdrawal ends a running call only if it names the offer that the call answered,
/// whichever connection it arrives on.
#[tokio::test(flavor = "multi_thread")]
async fn a_withdrawal_of_another_offer_leaves_a_running_call_alone() {
    let mut answered = ScriptedCall::connected_sorting_last().await;
    answered.send(ScriptedControl::hello(OFFER)).await;
    answered.prompts.wait_opened().await;
    answered.accept_prompt().await;
    // The peer never offered the call that the user placed.
    let mut placed = ScriptedCall::connected_sorting_last().await;
    let own = placed.place_call().await;
    placed.send(ScriptedControl::hello_ack(own)).await;
    placed
        .wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;

    for (call, offer_id) in [(&mut answered, OFFER + 1), (&mut placed, own)] {
        call.send(ScriptedControl::Withdraw { offer_id }).await;
        call.withdraw_waiting(offer_id).await;

        // Longer than a call that is told to end needs.
        sleep(Duration::from_secs(1)).await;
        assert_eq!(call.slot(), CallSlotState::ActiveDirect);
        assert_eq!(call.ends_heard(), 0);
    }
    answered
        .send(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;
    answered.hears_one_end().await;
    answered.shut_down().await;
    placed.shut_down().await;
}

/// The frontend plays a caller's ringtone only when the prompt carries one, and the prompt
/// carries one only while the user allows custom ringtones.
#[tokio::test(flavor = "multi_thread")]
async fn a_callers_ringtone_reaches_the_prompt_only_while_the_user_allows_it() {
    let ringtone = vec![0x5e; 64];
    for (allowed, shown) in [(true, Some(ringtone.clone())), (false, None)] {
        let mut call = ScriptedCall::connected().await;
        call.callee.telepathy.set_play_custom_ringtones(allowed);
        let mut offer = ScriptedControl::hello(OFFER);
        if let ScriptedControl::Hello { ringtone: sent, .. } = &mut offer {
            *sent = Some(ringtone.clone());
        }

        call.send(offer).await;
        call.prompts.wait_opened().await;

        let came_with = call.prompts.latest_ringtone.lock().unwrap().clone();
        assert_eq!(came_with, shown, "custom ringtones allowed: {allowed}");
        call.shut_down().await;
    }
}

/// An idle session checks the ringtone of an offer like a crossing offer's, and ends on
/// one that no app sends.
#[tokio::test(flavor = "multi_thread")]
async fn an_offer_with_an_oversized_ringtone_is_declined_and_ends_the_session() {
    const RINGTONE_LIMIT: usize = 4 * 1024 * 1024;
    let mut call = ScriptedCall::connected().await;
    let mut offer = ScriptedControl::hello(OFFER);
    if let ScriptedControl::Hello { ringtone, .. } = &mut offer {
        *ringtone = Some(vec![1; RINGTONE_LIMIT + 1]);
    }

    call.send(offer).await;

    let declined = ScriptedControl::Reject {
        offer_id: OFFER,
        reason: ScriptedRejectReason::Declined,
    };
    assert_eq!(read_scripted_control(&mut call.recv).await, declined);
    tokio::time::timeout(PROMPTLY, call.connection.closed())
        .await
        .expect("the session ends");
    assert_eq!(call.prompts_opened(), 0);
    call.shut_down().await;
}

/// An answer to an earlier offer says nothing about the call the user placed since.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_acceptance_leaves_the_call_the_user_placed_running() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let own = call.place_call().await;
    call.send(ScriptedControl::hello_ack(own)).await;
    call.wait_for_slot(CallSlotState::ActiveDirect, PROMPTLY)
        .await;

    call.send(ScriptedControl::hello_ack(own + 1)).await;

    // Longer than a call that is told to end needs.
    sleep(Duration::from_secs(1)).await;
    assert_eq!(call.slot(), CallSlotState::ActiveDirect);
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}

/// A crossing offer is checked like any other one.
#[tokio::test(flavor = "multi_thread")]
async fn a_crossing_offer_with_an_oversized_ringtone_is_declined() {
    const RINGTONE_LIMIT: usize = 4 * 1024 * 1024;
    for (length, answer) in [
        (RINGTONE_LIMIT, ScriptedControl::hello_ack(OFFER)),
        (
            RINGTONE_LIMIT + 1,
            ScriptedControl::Reject {
                offer_id: OFFER,
                reason: ScriptedRejectReason::Declined,
            },
        ),
    ] {
        let mut call = ScriptedCall::connected_sorting_last().await;
        call.place_call().await;
        let mut offer = ScriptedControl::hello(OFFER);
        if let ScriptedControl::Hello { ringtone, .. } = &mut offer {
            *ringtone = Some(vec![1; length]);
        }

        call.send(offer).await;

        assert_eq!(
            read_scripted_control(&mut call.recv).await,
            answer,
            "a ringtone of {length} bytes"
        );
        call.shut_down().await;
    }
}

/// A member leaves and joins again on one connection while the room is muted, so nothing is
/// sent in between.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_rejoins_a_muted_room_hears_it_after_unmute() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    call.callee.telepathy.set_muted(true);
    let (_, own_offer) = offer_room(&mut call).await;
    call.send(ScriptedControl::hello_ack(own_offer)).await;
    let peer = call.caller.get_peer_id().to_string();
    wait_for_room_join_count(&call.states, &peer, 1).await;
    for rejoined in 1..=2 {
        call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
            .await;
        wait_for_room_leave_count(&call.states, &peer, rejoined).await;
        let offer = call.read_offer().await;
        call.send(ScriptedControl::hello_ack(offer)).await;
        wait_for_room_join_count(&call.states, &peer, rejoined + 1).await;
    }

    call.callee.telepathy.set_muted(false);

    let audio = async {
        while call.connection.read_datagram().await.unwrap().len() == KEEP_ALIVE_PACKET_SIZE {}
    };
    tokio::time::timeout(PROMPTLY, audio)
        .await
        .expect("the member must hear the room");
    call.shut_down().await;
}

/// A member that left keeps its connection, so only the room can stop sending to it.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_left_a_room_gets_no_more_of_its_audio() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let (_, own_offer) = offer_room(&mut call).await;
    call.send(ScriptedControl::hello_ack(own_offer)).await;
    let peer = call.caller.get_peer_id().to_string();
    wait_for_room_join_count(&call.states, &peer, 1).await;
    tokio::time::timeout(PROMPTLY, call.connection.read_datagram())
        .await
        .expect("the member hears the room")
        .unwrap();

    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    wait_for_room_leave_count(&call.states, &peer, 1).await;

    // What was on its way still arrives. A room that kept sending would never pause.
    let quiet = async {
        let pause = Duration::from_secs(1);
        while let Ok(packet) = tokio::time::timeout(pause, call.connection.read_datagram()).await {
            packet.expect("the member stays connected");
        }
    };
    tokio::time::timeout(PROMPTLY, quiet)
        .await
        .expect("the member left and still hears the room");
    call.shut_down().await;
}
