use super::{
    CALLEE_OFFER_WINDOW, DEADLINE_SLACK, Harness, ParkedWinningDial, SESSION_REPLACED, call_ended,
    holds_within, slot_state,
};
use crate::harness::{
    PendingAcceptProbe, ScriptedControl, ScriptedRecv, ScriptedRejectReason, ScriptedSend,
    accept_scripted_stream, call_state_snapshot, init_test_tracing, read_scripted_control,
    read_scripted_control_within, send_scripted_control, wait_for_log_line, wait_for_slot_idle,
};
use iroh::Endpoint;
use iroh::endpoint::Connection;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CallState, Contact};
use tokio::time::{Instant, sleep};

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
