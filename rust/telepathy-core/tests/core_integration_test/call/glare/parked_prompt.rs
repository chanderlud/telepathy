use crate::harness;
use crate::harness::{
    CallbackSpec, ClientHarness, DEFAULT_SAMPLE_RATE, PendingAcceptProbe, ScriptedControl,
    TwoClientShutdownGuard, assert_call_slot_idle, assert_no_busy_end, bind_scripted_peer,
    build_client, build_client_with, build_client_with_accept_probe, call_state_snapshot,
    init_test_tracing, log_lines_containing, open_scripted_session_with_window,
    read_scripted_control, send_scripted_control, shared_relay_map, wait_for_connected,
    wait_for_log_line, wait_for_sessions, wait_for_slot_idle,
};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::{Endpoint, PublicKey, RelayMap, SecretKey};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};
use tokio::time::sleep;
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};

// A protocol peer lets the test decide exactly when the original offer is
// replayed and whether the replacement sends any more control messages.
struct ScriptedPromptGlare {
    key_a: SecretKey,
    contact_a: Contact,
    contact_b: Contact,
    endpoint_a: Endpoint,
    client_b: ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    accept_probe_b: PendingAcceptProbe,
    call_states_b: Arc<Mutex<Vec<CallState>>>,
    offer: ScriptedControl,
    _predecessor: Connection,
    _old_send: FramedWrite<SendStream, LengthDelimitedCodec>,
    old_recv: FramedRead<RecvStream, LengthDelimitedCodec>,
}

impl ScriptedPromptGlare {
    async fn land_winning_dial(&self) -> Connection {
        self.client_b.session_status_probe.release_connecting();
        tokio::time::timeout(Duration::from_secs(5), async {
            self.endpoint_a.accept().await.unwrap().await.unwrap()
        })
        .await
        .expect("accept the callee's winning dial")
    }
}

/// Returns once Alice's offer rings at Bob while his own winning dial is still parked at
/// `Connecting`.
async fn setup_parked_prompt_glare(
    relay_map: &iroh::RelayMap,
    codec_config: &CodecConfig,
) -> (
    ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    Contact,
    Contact,
    PendingAcceptProbe,
    Arc<Mutex<Vec<CallState>>>,
) {
    // Bob sorts first, so his outbound dial wins the collision.
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_b.public() < key_a.public() {
            break (key_a, key_b);
        }
    };
    let contact_a = Contact::new(
        "parked-prompt-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "parked-prompt-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_b = PendingAcceptProbe::default();

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client_with_accept_probe(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_b.clone(),
        accept_probe_b.clone(),
    )
    .await;

    client_b.session_status_probe.park_connecting();
    client_b.telepathy.start_session(&contact_a).await;
    client_b
        .session_status_probe
        .wait_for(
            contact_a.get_peer_id().as_bytes(),
            SessionStatus::Connecting,
        )
        .await;

    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");
    accept_probe_b.wait_opened().await;

    (
        client_a,
        client_b,
        contact_a,
        contact_b,
        accept_probe_b,
        call_states_a,
    )
}

/// Alice holds the incoming dial before publication. Bob's old session
/// must have dropped its prompt guard before the test resets or hangs up.
async fn wait_for_prompt_parked(peer_a: &PublicKey) {
    let peer = peer_a.to_string();
    wait_for_log_line(
        &["session_stopped_during_accept_prompt", &peer],
        "Bob's listener was replaced during the prompt",
    )
    .await;
    wait_for_log_line(
        &["session_cleaned_up", &peer],
        "Bob's old listener finished parking the prompt",
    )
    .await;
}

/// A caller can withdraw an open offer during glare while the callee's winning
/// dial is still in flight.
#[tokio::test(flavor = "multi_thread")]
async fn caller_hang_up_racing_callee_glare_win_releases_callee_slot() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let (client_a, client_b, contact_a, contact_b, accept_probe_b, call_states_a) =
        setup_parked_prompt_glare(relay_map, &codec_config).await;
    let peer_a = contact_a.get_peer_id();
    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    // Bob's winning dial is still held at Connecting.
    client_a.telepathy.end_call().await;
    tokio::time::timeout(Duration::from_secs(3), accept_probe_b.wait_cancelled())
        .await
        .expect("bob's prompt must close promptly when alice hangs up during glare");
    wait_for_log_line(
        &["accept_prompt_offer_withdrawn", &peer_a.to_string()],
        "Bob must have processed Alice's Withdraw on the predecessor",
    )
    .await;

    let room_members = harness::sorted_room_members(&contact_a, &contact_b);
    // Bob joins as soon as the prompt closes, while the winning dial is gated.
    let join_b = client_b.telepathy.join_room(room_members.clone()).await;
    client_b.session_status_probe.release_connecting();
    let join_a = client_a.telepathy.join_room(room_members).await;
    let states_a = call_state_snapshot(&call_states_a);
    let opened_prompts = accept_probe_b.opened.load(Relaxed);

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;

    join_b.expect("bob's slot must be free once his prompt shows as cancelled");
    join_a.expect("alice should join the room after hanging up");
    assert_eq!(
        opened_prompts, 1,
        "the hang-up must not lead to a second prompt"
    );
    assert_no_busy_end(&states_a, "caller after hang-up and room join");
}

#[tokio::test(flavor = "multi_thread")]
async fn reset_sessions_cancels_parked_accept_prompt() {
    init_test_tracing();
    let fixture =
        setup_scripted_prompt_glare(shared_relay_map(), &CodecConfig::new(true, true, 5.0)).await;
    let client_b = &fixture.client_b;
    let accept_probe_b = &fixture.accept_probe_b;

    // The scripted caller never re-drives its offer, so nothing adopts the prompt.
    let _winner = fixture.land_winning_dial().await;
    wait_for_prompt_parked(&fixture.contact_a.get_peer_id()).await;

    assert_eq!(accept_probe_b.cancelled.load(Relaxed), 0);
    tokio::join!(
        client_b.telepathy.shutdown(),
        accept_probe_b.wait_cancelled()
    );
    wait_for_slot_idle(
        client_b,
        "reset must release the parked prompt's retained pending generation",
    )
    .await;

    assert_eq!(accept_probe_b.opened.load(Relaxed), 1);
    assert_eq!(accept_probe_b.cancelled.load(Relaxed), 1);
    assert_eq!(accept_probe_b.accepted.load(Relaxed), 0);
    fixture.endpoint_a.close().await;
}

async fn setup_scripted_prompt_glare(
    relay_map: &RelayMap,
    codec_config: &CodecConfig,
) -> ScriptedPromptGlare {
    let (key_a, key_b) = loop {
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        if key_b.public() < key_a.public() {
            break (key_a, key_b);
        }
    };
    let peer_a = key_a.public();
    let peer_b = key_b.public();
    let contact_a = Contact::new("Alicja Wiśniewska".into(), peer_a.to_string()).unwrap();
    let contact_b = Contact::new("Bartholomew O'Neill".into(), peer_b.to_string()).unwrap();
    let endpoint_a = bind_scripted_peer(relay_map, key_a.clone()).await;
    harness::shared_address_lookup().add_endpoint_info(endpoint_a.addr());
    let accept_probe_b = PendingAcceptProbe::default();
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let client_b = build_client_with(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_b.clone(),
        CallbackSpec {
            accept_probe: Some(accept_probe_b.clone()),
            ..Default::default()
        },
    )
    .await;

    client_b.session_status_probe.park_connecting();
    client_b.telepathy.start_session(&contact_a).await;
    client_b
        .session_status_probe
        .wait_for(peer_a.as_bytes(), SessionStatus::Connecting)
        .await;
    // The goodbye of the replaced session needs several round trips through this window,
    // so it only arrives if that session waits for it.
    let (predecessor, mut old_send, old_recv) =
        open_scripted_session_with_window(&endpoint_a, peer_b, 4).await;
    let offer = ScriptedControl::Hello {
        ringtone: None,
        sample_rate: DEFAULT_SAMPLE_RATE,
        codec_enabled: true,
        vbr: true,
        residual_bits: 5.0,
        room_hash: None,
        offer_id: 1,
    };
    send_scripted_control(&mut old_send, offer.clone()).await;
    accept_probe_b.wait_opened().await;
    ScriptedPromptGlare {
        key_a,
        contact_a,
        contact_b,
        endpoint_a,
        client_b,
        accept_probe_b,
        call_states_b,
        offer,
        _predecessor: predecessor,
        _old_send: old_send,
        old_recv,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn transferred_accept_prompt_timeout_cancels_without_reparking() {
    init_test_tracing();
    let fixture =
        setup_scripted_prompt_glare(shared_relay_map(), &CodecConfig::new(true, true, 5.0)).await;
    let client_b = &fixture.client_b;
    let accept_probe_b = &fixture.accept_probe_b;
    let peer_a = fixture.contact_a.get_peer_id();
    let predecessor_id = client_b.telepathy.session_id(&peer_a).await.unwrap();
    let original_owner = client_b.telepathy.call_slot().snapshot();
    assert_eq!(original_owner.state, CallSlotState::PendingIncoming);
    assert_eq!(original_owner.direct_peer, Some(peer_a));

    let winner = fixture.land_winning_dial().await;
    let (send, _recv) = tokio::time::timeout(Duration::from_secs(5), winner.accept_bi())
        .await
        .expect("the winner must bootstrap its session stream")
        .expect("accept the winner's stream");
    let mut send = LengthDelimitedCodec::builder()
        .length_field_type::<u64>()
        .new_write(send);
    wait_for_prompt_parked(&peer_a).await;
    send_scripted_control(&mut send, fixture.offer.clone()).await;
    // Keep the stream open and silent so only the callee's deadline can end the prompt.
    let replacement_id = client_b.telepathy.session_id(&peer_a).await.unwrap();
    assert_ne!(replacement_id, predecessor_id);
    let replacement_id = replacement_id.to_string();
    wait_for_log_line(
        &[
            "accept_prompt_transferred",
            &peer_a.to_string(),
            &replacement_id,
        ],
        "the winning session must adopt the original unanswered prompt",
    )
    .await;
    assert_eq!(client_b.telepathy.call_slot().snapshot(), original_owner);
    assert_eq!(accept_probe_b.cancelled.load(Relaxed), 0);

    wait_for_log_line(
        &[
            "accept_prompt_offer_expired",
            &peer_a.to_string(),
            &replacement_id,
        ],
        "the adopted prompt must expire on the winning session",
    )
    .await;
    accept_probe_b.wait_cancelled().await;
    wait_for_slot_idle(
        client_b,
        "adopted prompt expiry must release its captured pending generation",
    )
    .await;
    assert_eq!(accept_probe_b.opened.load(Relaxed), 1);
    assert_eq!(accept_probe_b.cancelled.load(Relaxed), 1);
    assert_eq!(accept_probe_b.accepted.load(Relaxed), 0);
    assert!(
        log_lines_containing(&["parked_accept_transfer_expired", &peer_a.to_string()]).is_empty()
    );

    client_b.telepathy.shutdown().await;
    fixture.endpoint_a.close().await;
}

/// The callee accepts on the predecessor while its winning dial is parked.
/// The old control stream must carry a replacement Goodbye before any HelloAck.
#[tokio::test(flavor = "multi_thread")]
async fn accepted_prompt_on_stale_session_aborts_before_hello_ack() {
    /// `GoodbyeReason::SessionReplaced`.
    const SESSION_REPLACED: u32 = 4;
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let mut fixture = setup_scripted_prompt_glare(relay_map, &codec_config).await;
    let peer_a = fixture.contact_a.get_peer_id();
    let client_b = &fixture.client_b;
    let accept_probe_b = &fixture.accept_probe_b;
    let call_states_b = &fixture.call_states_b;
    let predecessor_id = client_b.telepathy.session_id(&peer_a).await.unwrap();

    accept_probe_b.accept();
    accept_probe_b.wait_accepted().await;
    wait_for_log_line(
        &[
            "hello_ack_held_for_winning_dial",
            &predecessor_id.to_string(),
        ],
        "the predecessor's accepted answer must wait for the callee's dial",
    )
    .await;
    let winner = fixture.land_winning_dial().await;

    // The reason tells the caller how long to wait for the offer's next session.
    assert_eq!(
        read_scripted_control(&mut fixture.old_recv).await,
        ScriptedControl::Goodbye {
            reason: SESSION_REPLACED
        },
        "the accepted predecessor must abort before any HelloAck is sent"
    );
    wait_for_log_line(
        &["session_cleaned_up", &predecessor_id.to_string()],
        "the obsolete negotiation must exit after sending its goodbye",
    )
    .await;
    let winner_id = client_b.telepathy.session_id(&peer_a).await.unwrap();
    assert_ne!(winner_id, predecessor_id);
    assert!(
        !call_state_snapshot(call_states_b)
            .iter()
            .any(|state| matches!(state, CallState::Connected))
    );
    assert_eq!(accept_probe_b.cancelled.load(Relaxed), 0);
    assert_eq!(accept_probe_b.accepted.load(Relaxed), 1);

    winner.close(
        0u32.into(),
        b"scripted caller disconnected without redriving the offer",
    );
    fixture.endpoint_a.close().await;
    client_b
        .session_status_probe
        .wait_for(peer_a.as_bytes(), SessionStatus::Inactive)
        .await;
    // Bob accepted, so his app shows the call until Alice can no longer re-drive it.
    let ends = || {
        call_state_snapshot(call_states_b)
            .iter()
            .filter(|state| matches!(state, CallState::CallEnded(..)))
            .count()
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while ends() == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "bob must hear that the call he accepted ended"
        );
        sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(ends(), 1);
    assert_call_slot_idle(client_b, "the slot is free when bob hears the end");

    let contact_a = fixture.contact_a;
    let contact_b = fixture.contact_b;
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let client_a = build_client(
        relay_map,
        fixture.key_a,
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
    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, client_b, &contact_a).await;
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start a fresh call");
    accept_probe_b.wait_opened_count(2).await;
    accept_probe_b.accept();
    wait_for_connected(&call_states_a, "alice recovery call").await;
    wait_for_connected(call_states_b, "bob recovery call").await;

    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
