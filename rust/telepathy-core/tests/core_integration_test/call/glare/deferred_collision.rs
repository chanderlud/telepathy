use crate::harness::{
    DEFAULT_SAMPLE_RATE, PendingAcceptProbe, ScriptedControl, assert_call_slot_idle,
    bind_scripted_peer, build_client, build_client_with_accept_probe, call_state_snapshot,
    init_test_tracing, log_lines_containing, open_scripted_session, read_scripted_control,
    shared_relay_map, wait_for_log_line, wait_for_stable_session_pair,
};
use iroh::SecretKey;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};

#[tokio::test(flavor = "multi_thread")]
async fn deferred_collision_before_prompt_preserves_original_call() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() < key_b.public() {
            break (key_a, key_b);
        }
    };
    let replacement_key_b = key_b.clone();
    let contact_a = Contact::new(
        "incoming-collision-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "incoming-collision-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let replacement_accept_probe = PendingAcceptProbe::default();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));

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
        call_states_a.clone(),
    )
    .await;
    let endpoint_b = bind_scripted_peer(relay_map, key_b).await;
    let (predecessor, _predecessor_send, mut predecessor_recv) =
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
        .expect("caller should publish the scripted predecessor");

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("original caller should start the pending outgoing call");
    assert!(
        matches!(
            read_scripted_control(&mut predecessor_recv).await,
            ScriptedControl::Hello { .. }
        ),
        "the predecessor must receive the original offer before the collision"
    );
    let pending_owner = client_a.telepathy.call_slot().snapshot();
    assert_eq!(pending_owner.state, CallSlotState::PendingOutgoing);
    assert_eq!(pending_owner.direct_peer, Some(peer_b));

    let replacement_client_b = build_client_with_accept_probe(
        relay_map,
        replacement_key_b,
        vec![contact_a.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
        replacement_accept_probe.clone(),
    )
    .await;
    replacement_client_b
        .telepathy
        .start_session(&contact_a)
        .await;
    wait_for_log_line(
        &[
            "session_collision_deferred_candidate",
            &peer_b.to_string(),
            &predecessor_id.to_string(),
        ],
        "the replacement must defer behind the silent predecessor",
    )
    .await;
    assert_eq!(replacement_accept_probe.opened.load(Relaxed), 0);

    predecessor.close(0u32.into(), b"predecessor stopped");
    wait_for_log_line(
        &[
            "session_collision_candidate_promoted",
            &predecessor_id.to_string(),
        ],
        "the registered candidate must take over after the predecessor stops",
    )
    .await;

    wait_for_stable_session_pair(
        &client_a,
        &peer_b,
        &replacement_client_b,
        &peer_a,
        Some(predecessor_id),
    )
    .await;
    replacement_accept_probe.wait_opened().await;

    let prompted_owner = client_a.telepathy.call_slot().snapshot();
    assert_eq!(
        prompted_owner, pending_owner,
        "original outgoing ownership must survive collision through replacement prompt"
    );
    assert_eq!(replacement_accept_probe.opened.load(Relaxed), 1);
    assert!(
        !call_state_snapshot(&call_states_a)
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(_, _))),
        "collision replacement must not terminalize the original outgoing call"
    );

    client_a.telepathy.end_call().await;
    replacement_accept_probe.wait_cancelled().await;
    assert_call_slot_idle(
        &client_a,
        "caller slot must release after ending retained call",
    );
    assert_call_slot_idle(
        &replacement_client_b,
        "replacement callee slot must release before prompt cancellation is visible",
    );
    replacement_client_b.telepathy.shutdown().await;
    client_a.telepathy.shutdown().await;
    endpoint_b.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn aborted_deferred_collision_terminalizes_original_call_once() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_a.public() < key_b.public() {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new("candidate-abort-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("candidate-abort-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_a = contact_a.get_peer_id();
    let peer_b = contact_b.get_peer_id();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));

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
        call_states_a.clone(),
    )
    .await;
    let endpoint_b = bind_scripted_peer(relay_map, key_b).await;
    let (predecessor, _predecessor_send, mut predecessor_recv) =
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
        .expect("caller should publish the scripted predecessor");

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("original caller should start the pending call");
    assert!(
        matches!(
            read_scripted_control(&mut predecessor_recv).await,
            ScriptedControl::Hello { .. }
        ),
        "the predecessor must receive the original offer before the collision"
    );
    let pending_owner = client_a.telepathy.call_slot().snapshot();
    assert_eq!(pending_owner.state, CallSlotState::PendingOutgoing);
    assert_eq!(pending_owner.direct_peer, Some(peer_b));

    let (candidate, mut candidate_send, _candidate_recv) =
        open_scripted_session(&endpoint_b, peer_a).await;
    wait_for_log_line(
        &[
            "session_collision_deferred_candidate",
            &peer_b.to_string(),
            &predecessor_id.to_string(),
        ],
        "the candidate must register before it aborts",
    )
    .await;
    wait_for_log_line(
        &["session_candidate_keepalive_received", &peer_b.to_string()],
        "the candidate must reach the deferred control-stream loop",
    )
    .await;

    candidate_send
        .get_mut()
        .finish()
        .expect("finish the candidate control stream");
    wait_for_log_line(
        &["session_candidate_stream_read_failure", &peer_b.to_string()],
        "the caller must observe the candidate abort while the predecessor is live",
    )
    .await;
    candidate.close(0u32.into(), b"candidate aborted");
    assert_eq!(
        client_a.telepathy.session_id(&peer_b).await,
        Some(predecessor_id)
    );
    assert_eq!(client_a.telepathy.call_slot().snapshot(), pending_owner);

    predecessor.close(0u32.into(), b"predecessor stopped");
    client_a
        .session_status_probe
        .wait_for(peer_b.as_bytes(), SessionStatus::Inactive)
        .await;

    assert_call_slot_idle(
        &client_a,
        "aborted candidate must release original pending outgoing ownership",
    );
    assert!(client_a.telepathy.session_id(&peer_b).await.is_none());
    client_a.telepathy.shutdown().await;
    let states_a = call_state_snapshot(&call_states_a);
    let terminal_states: Vec<_> = states_a
        .iter()
        .filter(|state| matches!(state, CallState::CallEnded(_, _)))
        .collect();
    assert_eq!(
        terminal_states.len(),
        1,
        "aborted candidate must emit exactly one terminal state; states={states_a:?}"
    );
    assert!(matches!(
        terminal_states[0],
        CallState::CallEnded(message, true)
            if message == "candidate-abort-b did not accept the call because the session was stopped"
    ));

    assert!(
        log_lines_containing(&[
            "session_collision_candidate_promoted",
            &predecessor_id.to_string()
        ])
        .is_empty()
    );
    endpoint_b.close().await;
}
