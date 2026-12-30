use super::{
    CALLEE_OFFER_WINDOW, CALLER_OFFER_MARGIN, DEADLINE_SLACK, HELLO_TIMEOUT, RINGTONE, call_ended,
    holds_within, mock_host, next_offer, ordered_keys, scripted_callee, wait_connected_to,
};
use crate::harness::{
    DEFAULT_SAMPLE_RATE, PendingAcceptProbe, ScriptedControl, assert_call_slot_idle,
    bind_scripted_peer, build_client, build_client_with_accept_probe, call_state_snapshot,
    init_test_tracing, open_scripted_session, read_scripted_control_within, shared_relay_map,
    wait_for_log_line, wait_for_sessions, wait_for_slot_idle, write_without_pause,
};
use iroh::SecretKey;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CallState, CodecConfig, Contact};
use tokio::time::{Instant, sleep};

#[tokio::test(flavor = "multi_thread")]
async fn unanswered_accept_prompt_expires_with_caller_offer_window() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new(
        "expiring-offer-caller-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "expiring-offer-callee-b".to_string(),
        key_b.public().to_string(),
    )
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
    let client_b = build_client_with_accept_probe(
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
        accept_probe_b.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the call");
    accept_probe_b.wait_opened().await;

    accept_probe_b.wait_cancelled().await;
    assert_eq!(accept_probe_b.opened.load(Relaxed), 1);
    assert_eq!(accept_probe_b.accepted.load(Relaxed), 0);
    assert_call_slot_idle(
        &client_b,
        "offer expiry must release the pending incoming slot",
    );
    wait_for_slot_idle(&client_a, &peer_a.to_string()).await;

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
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
