use super::{
    CALLEE_OFFER_WINDOW, DEADLINE_SLACK, HELLO_TIMEOUT, ScriptedCallerSession, holds_within,
    mock_host, slot_state,
};
use crate::harness::{
    PendingAcceptProbe, ScriptedControl, ScriptedRejectReason, assert_call_slot_idle,
    bind_scripted_peer, build_client_with_accept_probe, call_state_snapshot, init_test_tracing,
    open_scripted_session, read_scripted_control_within, send_scripted_control, shared_relay_map,
    wait_for_log_line, wait_for_slot_idle,
};
use iroh::SecretKey;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CodecConfig, Contact, SessionStatus};
use tokio::time::{Instant, sleep};

#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_withdrawn_offer_buffered_on_a_candidate_never_prompts() {
    withdrawn_offer_buffered_on_a_candidate(0).await;
}

/// The same when the caller then withdraws more offers than the callee remembers, so only
/// the candidate still knows that the offer it buffered is withdrawn.
#[tokio::test(flavor = "multi_thread")]
async fn a_withdrawn_offer_buffered_on_a_candidate_never_prompts_once_it_is_forgotten() {
    /// `INCOMING_OFFERS_PER_PEER` in `directory/offers/incoming.rs`.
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
    !crate::harness::log_lines_containing(&["offer_withdrawn", peer, &offer]).is_empty()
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
