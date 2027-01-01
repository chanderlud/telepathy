//! An acceptance answers one offer, on the session it was given on or on one that
//! replaced it, while the frontend still shows the call. Whoever releases the call
//! reports its end once, and never after the local user hung up. The caller is scripted,
//! because the app never repeats an offer id or reports a lost session it still has.

mod audio_codec;
mod crossing_offers;
mod device_failures;
mod device_setup;
mod held_calls;
mod outgoing_call;
mod prompt_pause;
mod prompts;
mod replayed_offers;
mod room_offers;

use crate::harness::{
    CallbackCapturingAudioHost, CallbackSpec, ClientHarness, DeviceSelectionOperation,
    DeviceSelectionProbe, InputSampleRateGate, MOCK_DEVICE_ID, PendingAcceptProbe, ScriptedControl,
    ScriptedRecv, ScriptedSend, StreamErrorProbe, bind_scripted_peer, build_client_with,
    call_state_snapshot, init_test_tracing, open_scripted_session, open_scripted_session_with,
    read_scripted_control, read_scripted_control_within, send_scripted_control, shared_relay_map,
    wait_for_log_line,
};
use iroh::endpoint::Connection;
use iroh::{Endpoint, PublicKey, SecretKey};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};
use tokio::time::{Instant, sleep};

/// How long an acceptance can be carried to a replacement session
/// (`HELLO_TIMEOUT` in `engine/mod.rs`).
const ACCEPTANCE_WINDOW: Duration = Duration::from_secs(10);

/// Tags of `GoodbyeReason`.
const SESSION_STOPPED: u32 = 0;

const HUNG_UP: u32 = 3;

const SESSION_REPLACED: u32 = 4;

/// The offer the user accepts.
const OFFER: u64 = 0x5eca_11d0_0000_0001;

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
            .await
            .unwrap();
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
