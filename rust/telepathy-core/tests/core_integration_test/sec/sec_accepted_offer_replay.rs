//! A recorded accept answer must serve only the collision re-drive of the offer it
//! was given for. A caller that reuses an already-answered offer id after that call
//! ended is placing a new call and must prompt again.

use crate::common;
use crate::common::{
    ClientHarness, DEFAULT_SAMPLE_RATE, PendingAcceptProbe, build_client_with_accept_probe,
    init_test_tracing, shared_relay_map, wait_for_slot_idle,
};
use futures_util::{SinkExt, StreamExt};
use iroh::endpoint::{Connection, RecvStream, SendStream, presets};
use iroh::{Endpoint, PublicKey, RelayMap, RelayMode, SecretKey};
use speedy::Writable;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};

// The session control protocol is crate-private. Script only the messages this test
// needs, over the same Iroh ALPN and length-delimited stream as a real peer.
const SESSION_ALPN: &[u8] = b"telepathy/session/3";
const CONTROL_HELLO_ACK: u32 = 1;
const CONTROL_REJECT: u32 = 2;
const CONTROL_GOODBYE: u32 = 4;
const CONTROL_KEEP_ALIVE: u32 = 6;
/// The core's `HELLO_TIMEOUT`, which is also the lifetime of a recorded accept answer.
const ACCEPTED_ANSWER_WINDOW: Duration = Duration::from_secs(10);
/// A fixed nonzero offer id, as a real caller's `offer_for` would publish.
const OFFER_ID: u64 = 0x6b1f_7d2e_4a9c_b305;
/// How long a wire exchange that must happen gets to happen.
const WIRE_BOUND: Duration = Duration::from_secs(5);

#[derive(Clone, Writable)]
enum ScriptedControl {
    #[speedy(tag = 0)]
    Hello {
        ringtone: Option<Vec<u8>>,
        sample_rate: u32,
        codec_enabled: bool,
        vbr: bool,
        residual_bits: f64,
        room_hash: Option<u64>,
        offer_id: u64,
    },
    #[speedy(tag = 6)]
    KeepAlive,
}

/// A valid direct-call offer with a realistic audio header and a fixed offer id.
fn direct_offer() -> ScriptedControl {
    ScriptedControl::Hello {
        ringtone: None,
        sample_rate: DEFAULT_SAMPLE_RATE,
        codec_enabled: true,
        vbr: true,
        residual_bits: 5.0,
        room_hash: None,
        offer_id: OFFER_ID,
    }
}

async fn bind_scripted_peer(relays: &RelayMap, key: SecretKey) -> Endpoint {
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    provider.kx_groups = vec![
        rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768,
        rustls::crypto::aws_lc_rs::kx_group::X25519,
    ];
    Endpoint::builder(presets::Empty)
        .secret_key(key)
        .crypto_provider(Arc::new(provider))
        .alpns(vec![SESSION_ALPN.to_vec()])
        .relay_mode(RelayMode::Custom(relays.clone()))
        .ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify())
        .address_lookup(common::shared_address_lookup().clone())
        .bind()
        .await
        .expect("bind the scripted peer")
}

/// A saved contact of the callee that speaks the session control protocol by hand.
struct ScriptedCaller {
    _connection: Connection,
    send: FramedWrite<SendStream, LengthDelimitedCodec>,
    recv: FramedRead<RecvStream, LengthDelimitedCodec>,
}

impl ScriptedCaller {
    /// Dials the callee and opens the session's control stream, as a real caller does.
    async fn dial(endpoint: &Endpoint, callee: PublicKey) -> Self {
        let (connection, send, recv) = tokio::time::timeout(WIRE_BOUND * 3, async {
            let connection = endpoint.connect(callee, SESSION_ALPN).await.unwrap();
            let (send, recv) = connection.open_bi().await.unwrap();
            let codec = LengthDelimitedCodec::builder()
                .length_field_type::<u64>()
                .to_owned();
            let mut send = codec.new_write(send);
            Self::write(&mut send, ScriptedControl::KeepAlive).await;
            (connection, send, codec.new_read(recv))
        })
        .await
        .expect("open a scripted control stream");
        Self {
            _connection: connection,
            send,
            recv,
        }
    }

    async fn write(
        send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
        message: ScriptedControl,
    ) {
        send.send(tokio_util::bytes::Bytes::from(
            message.write_to_vec().unwrap(),
        ))
        .await
        .expect("send a scripted control message");
    }

    async fn send(&mut self, message: ScriptedControl) {
        Self::write(&mut self.send, message).await;
    }

    /// The next control tag other than KeepAlive, or `None` when nothing arrives
    /// within `within`. Consumes keep-alives so they cannot mask an answer.
    async fn next_tag(&mut self, within: Duration) -> Option<u32> {
        tokio::time::timeout(within, async {
            loop {
                let frame = self
                    .recv
                    .next()
                    .await
                    .expect("control frame")
                    .expect("read control frame");
                let tag = u32::from_le_bytes(frame[..4].try_into().unwrap());
                if tag != CONTROL_KEEP_ALIVE {
                    return tag;
                }
            }
        })
        .await
        .ok()
    }
}

struct ReplayFixture {
    callee: ReplayCallee,
    accept_probe: PendingAcceptProbe,
    call_states: Arc<Mutex<Vec<CallState>>>,
    caller: ScriptedCaller,
    caller_endpoint: Endpoint,
    caller_id: PublicKey,
}

/// The callee under test, driven by the mock audio host.
type ReplayCallee = ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>;

/// A callee whose only saved contact is a scripted caller already connected to it.
async fn setup_accepted_offer_replay(relay_map: &RelayMap) -> ReplayFixture {
    let caller_key = SecretKey::generate();
    let callee_key = SecretKey::generate();
    let caller_id = caller_key.public();
    let callee_id = callee_key.public();
    let caller_contact =
        Contact::new("Alicja Wiśniewska".into(), caller_id.to_string()).expect("caller contact");
    let accept_probe = PendingAcceptProbe::default();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let callee = build_client_with_accept_probe(
        relay_map,
        callee_key,
        vec![caller_contact],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states.clone(),
        accept_probe.clone(),
    )
    .await;
    let caller_endpoint = bind_scripted_peer(relay_map, caller_key).await;
    common::shared_address_lookup().add_endpoint_info(caller_endpoint.addr());
    let caller = ScriptedCaller::dial(&caller_endpoint, callee_id).await;
    callee
        .session_status_probe
        .wait_for(
            caller_id.as_bytes(),
            SessionStatus::Connected {
                relayed: false,
                remote_address: String::new(),
            },
        )
        .await;
    ReplayFixture {
        callee,
        accept_probe,
        call_states,
        caller,
        caller_endpoint,
        caller_id,
    }
}

fn slot_state(callee: &ReplayCallee) -> CallSlotState {
    callee
        .telepathy
        .call_slot()
        .snapshot()
        .expect("call slot snapshot should succeed")
        .state
}

fn connected_count(call_states: &Arc<Mutex<Vec<CallState>>>) -> usize {
    call_states
        .lock()
        .unwrap()
        .iter()
        .filter(|state| matches!(state, CallState::Connected))
        .count()
}

/// Resolves once at least `expected` Connected callbacks were observed, or to
/// `false` when that does not happen within `within`.
async fn connected_reaches(
    call_states: &Arc<Mutex<Vec<CallState>>>,
    expected: usize,
    within: Duration,
) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        if connected_count(call_states) >= expected {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Places one direct call from the scripted caller, has the user accept it through
/// the platform prompt, lets the callee hang up locally, and returns once the call
/// slot is idle again. Returns when the user's accept was observed: the core records
/// its answer at that point.
async fn accepted_call_then_local_hangup(fixture: &mut ReplayFixture) -> tokio::time::Instant {
    let ReplayFixture {
        callee,
        accept_probe,
        call_states,
        caller,
        ..
    } = fixture;
    caller.send(direct_offer()).await;
    accept_probe.wait_opened().await;
    assert_eq!(slot_state(callee), CallSlotState::PendingIncoming);
    accept_probe.accept();
    accept_probe.wait_accepted().await;
    let accepted_at = tokio::time::Instant::now();
    assert_eq!(
        caller.next_tag(WIRE_BOUND).await,
        Some(CONTROL_HELLO_ACK),
        "the user's accept answers the first offer"
    );
    assert!(
        connected_reaches(call_states, 1, WIRE_BOUND).await,
        "the accepted call must reach Connected"
    );
    assert_eq!(slot_state(callee), CallSlotState::ActiveDirect);
    callee.telepathy.end_call().await;
    assert_eq!(
        caller.next_tag(WIRE_BOUND).await,
        Some(CONTROL_GOODBYE),
        "the local hang-up reaches the caller"
    );
    wait_for_slot_idle(callee, "callee after the first call").await;
    accepted_at
}

#[derive(Debug)]
enum ReplayResponse {
    /// The callee opened a fresh accept prompt for the replayed offer.
    Prompted,
    /// The callee wrote a control answer before any prompt.
    Answered(u32),
    /// The callee reported a Connected call without a prompt.
    Connected,
    /// Nothing reached the caller and no prompt opened within the bound.
    Silent,
}

/// Sends the replayed offer and reports what the callee does first: prompt, answer
/// on the wire, or a Connected call.
async fn replay_offer(fixture: &mut ReplayFixture) -> ReplayResponse {
    let ReplayFixture {
        callee: _,
        accept_probe,
        call_states,
        caller,
        ..
    } = fixture;
    let prompts_before = accept_probe.opened.load(Relaxed);
    let connected_before = connected_count(call_states);
    caller.send(direct_offer()).await;
    tokio::select! {
        _ = accept_probe.wait_opened_count(prompts_before + 1) => ReplayResponse::Prompted,
        tag = caller.next_tag(WIRE_BOUND) => match tag {
            Some(tag) => ReplayResponse::Answered(tag),
            None => ReplayResponse::Silent,
        },
        connected = connected_reaches(call_states, connected_before + 1, WIRE_BOUND) => {
            if connected { ReplayResponse::Connected } else { ReplayResponse::Silent }
        }
    }
}

/// A caller that re-sends the offer id of a call the user already answered, after
/// that call ended, is placing a new call: the callee must prompt again before it
/// answers anything. The recorded answer may only serve the collision re-drive of
/// the very negotiation it was given for.
#[tokio::test(flavor = "multi_thread")]
async fn sec_accepted_offer_replay_prompts_again_after_call_ends() {
    init_test_tracing();
    let mut fixture = setup_accepted_offer_replay(shared_relay_map()).await;
    let caller_id = fixture.caller_id;
    let session_before = fixture
        .callee
        .telepathy
        .session_id(&caller_id)
        .await
        .expect("the caller's session is published");

    let accepted_at = accepted_call_then_local_hangup(&mut fixture).await;

    // The replay lands on the same live session, inside the recorded answer's
    // window, after the accepted call has ended: no collision re-drive happened.
    let replay_delay = accepted_at.elapsed();
    assert!(
        replay_delay < ACCEPTED_ANSWER_WINDOW,
        "the replay must land inside the {ACCEPTED_ANSWER_WINDOW:?} answer window; it took {replay_delay:?}"
    );
    assert_eq!(
        fixture.callee.telepathy.session_id(&caller_id).await,
        Some(session_before),
        "the replay must arrive on the session that carried the accepted call"
    );
    assert_eq!(slot_state(&fixture.callee), CallSlotState::Idle);

    let response = replay_offer(&mut fixture).await;
    let prompts_opened = fixture.accept_probe.opened.load(Relaxed);
    let connected_calls = connected_count(&fixture.call_states);
    assert!(
        matches!(response, ReplayResponse::Prompted),
        "the replayed offer id {OFFER_ID:#x} was answered with {response:?} instead of a \
         new accept prompt after its accepted call ended (prompts opened={prompts_opened}, \
         Connected callbacks={connected_calls}, slot={:?})",
        slot_state(&fixture.callee)
    );

    // While the fresh prompt is open and unanswered, nothing may reach the caller.
    assert_eq!(
        fixture.caller.next_tag(Duration::from_secs(2)).await,
        None,
        "no HelloAck may precede the user's decision on the replayed offer"
    );
    assert_eq!(slot_state(&fixture.callee), CallSlotState::PendingIncoming);

    // Decline through the public hang-up; the caller hears Reject.
    fixture.callee.telepathy.end_call().await;
    assert_eq!(
        fixture.caller.next_tag(WIRE_BOUND).await,
        Some(CONTROL_REJECT),
        "declining the replayed offer answers Reject"
    );
    wait_for_slot_idle(&fixture.callee, "callee after declining the replay").await;

    fixture.callee.telepathy.shutdown().await;
    fixture.caller_endpoint.close().await;
}

/// An answer applied to a replay must not be recorded again: ending the replayed
/// call and replaying the same offer id once more must still prompt.
#[tokio::test(flavor = "multi_thread")]
async fn sec_accepted_offer_replay_does_not_refresh_consent() {
    init_test_tracing();
    let mut fixture = setup_accepted_offer_replay(shared_relay_map()).await;
    let accepted_at = accepted_call_then_local_hangup(&mut fixture).await;
    let connected_before = connected_count(&fixture.call_states);

    // First replay. A fixed callee prompts; the current one answers at once.
    let first = replay_offer(&mut fixture).await;
    match first {
        ReplayResponse::Prompted => {
            fixture.accept_probe.accept();
            assert_eq!(
                fixture.caller.next_tag(WIRE_BOUND).await,
                Some(CONTROL_HELLO_ACK),
                "accepting the replayed prompt answers the offer"
            );
        }
        ReplayResponse::Answered(CONTROL_HELLO_ACK) => {}
        other => panic!("unexpected first replay response {other:?}"),
    }
    assert!(
        connected_reaches(&fixture.call_states, connected_before + 1, WIRE_BOUND).await,
        "the replayed call must be up before it is ended"
    );
    fixture.callee.telepathy.end_call().await;
    assert_eq!(
        fixture.caller.next_tag(WIRE_BOUND).await,
        Some(CONTROL_GOODBYE),
        "the local hang-up reaches the caller"
    );
    wait_for_slot_idle(&fixture.callee, "callee after the replayed call").await;

    // Second replay, inside the window the first replay's answer would have refreshed.
    let second_delay = accepted_at.elapsed();
    assert!(
        second_delay < ACCEPTED_ANSWER_WINDOW,
        "the second replay must land inside the {ACCEPTED_ANSWER_WINDOW:?} answer window; it took {second_delay:?}"
    );
    let second = replay_offer(&mut fixture).await;
    let prompts_opened = fixture.accept_probe.opened.load(Relaxed);
    assert!(
        matches!(second, ReplayResponse::Prompted),
        "the answer applied to the first replay was recorded again and authorized a \
         third call with {second:?} instead of a new accept prompt (prompts opened={prompts_opened})"
    );

    fixture.callee.telepathy.end_call().await;
    assert_eq!(
        fixture.caller.next_tag(WIRE_BOUND).await,
        Some(CONTROL_REJECT)
    );
    wait_for_slot_idle(&fixture.callee, "callee after declining the second replay").await;

    fixture.callee.telepathy.shutdown().await;
    fixture.caller_endpoint.close().await;
}
