//! Security: a stored accept answer may only authorize the same still-pending offer
//! after a session collision. Once the accepted call has ended, the peer must not be
//! able to re-present the same offer id and receive a new call without a fresh prompt.

use crate::common;
use crate::common::{
    CallbackCapturingAudioHost, DEFAULT_SAMPLE_RATE, DeviceSelectionOperation,
    DeviceSelectionProbe, ManagerLifecycle, PendingAcceptProbe, StreamErrorProbe,
    build_client_with_options_and_initial_contacts, call_state_snapshot, init_test_tracing,
    shared_relay_map, wait_for_slot_idle,
};
use futures_util::{SinkExt, StreamExt};
use iroh::endpoint::presets;
use iroh::{Endpoint, PublicKey, RelayMap, RelayMode, SecretKey};
use speedy::Writable;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_core::types::Contact;
use telepathy_core::types::{CallState, CodecConfig, SessionStatus};
use tokio::time::sleep;
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};

// The session control protocol is crate-private. Script only the messages this
// test needs, over the same Iroh ALPN and length-delimited stream as a real peer.
// speedy encodes enum tags as little-endian u32 by default.
const SESSION_ALPN: &[u8] = b"telepathy/session/3";
const CONTROL_HELLO_ACK: u32 = 1;
const CONTROL_KEEP_ALIVE: u32 = 6;
/// `GoodbyeReason::None`: the caller hung up normally.
const GOODBYE_REASON_NONE: u32 = 3;

const REPLAYED_OFFER_ID: u64 = 0x5f3a_9c1e_d2b4_8e07;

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
    #[speedy(tag = 4)]
    Goodbye { reason: u32 },
    #[speedy(tag = 6)]
    KeepAlive,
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

async fn open_scripted_session(
    endpoint: &Endpoint,
    peer: PublicKey,
) -> (
    iroh::endpoint::Connection,
    FramedWrite<iroh::endpoint::SendStream, LengthDelimitedCodec>,
    FramedRead<iroh::endpoint::RecvStream, LengthDelimitedCodec>,
) {
    tokio::time::timeout(Duration::from_secs(15), async {
        let connection = endpoint.connect(peer, SESSION_ALPN).await.unwrap();
        let (send, recv) = connection.open_bi().await.unwrap();
        let codec = LengthDelimitedCodec::builder()
            .length_field_type::<u64>()
            .to_owned();
        let mut send = codec.new_write(send);
        send_scripted_control(&mut send, ScriptedControl::KeepAlive).await;
        (connection, send, codec.new_read(recv))
    })
    .await
    .expect("open a scripted control stream")
}

async fn send_scripted_control(
    send: &mut FramedWrite<iroh::endpoint::SendStream, LengthDelimitedCodec>,
    message: ScriptedControl,
) {
    send.send(tokio_util::bytes::Bytes::from(
        message.write_to_vec().unwrap(),
    ))
    .await
    .expect("send a scripted control message");
}

async fn read_scripted_control_tag(
    recv: &mut FramedRead<iroh::endpoint::RecvStream, LengthDelimitedCodec>,
) -> u32 {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let frame = recv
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
    .expect("receive a control message other than KeepAlive")
}

fn count(states: &[CallState], predicate: impl Fn(&CallState) -> bool) -> usize {
    states.iter().filter(|state| predicate(state)).count()
}

fn is_connected(state: &CallState) -> bool {
    matches!(state, CallState::Connected)
}

fn is_remote_call_ended(state: &CallState) -> bool {
    matches!(state, CallState::CallEnded(_, true))
}

fn open_input_count(probe: &DeviceSelectionProbe) -> usize {
    probe
        .snapshot()
        .iter()
        .filter(|(operation, _)| *operation == DeviceSelectionOperation::OpenInput)
        .count()
}

async fn wait_until(deadline_label: &str, mut condition: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        if condition() {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {deadline_label}"
        );
        sleep(Duration::from_millis(50)).await;
    }
}

/// A saved contact whose call the user accepted and that then ended normally must
/// not be able to re-present the same offer id and receive a fresh connected call.
/// The replayed offer has to raise a new accept prompt, and nothing may touch the
/// microphone until the user answers it.
#[tokio::test(flavor = "multi_thread")]
async fn sec_replayed_accepted_offer_requires_new_prompt() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_victim = SecretKey::generate();
    let key_attacker = SecretKey::generate();
    let contact_attacker = Contact::new(
        "Mallory Finch".to_string(),
        key_attacker.public().to_string(),
    )
    .expect("attacker contact invalid");
    let peer_victim = key_victim.public();
    let peer_attacker = contact_attacker.get_peer_id();

    let accept_probe = PendingAcceptProbe::default();
    let device_probe = DeviceSelectionProbe::default();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let host = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
        .with_device_selection_probe(device_probe.clone());
    // The attacker is a saved contact; the victim does not dial it, so the single
    // session between them is the one the attacker opens below.
    let client = build_client_with_options_and_initial_contacts(
        relay_map,
        key_victim,
        vec![contact_attacker.clone()],
        vec![],
        &codec_config,
        host,
        call_states.clone(),
        Some(accept_probe.clone()),
        ManagerLifecycle::Single,
    )
    .await;

    let attacker = bind_scripted_peer(relay_map, key_attacker).await;
    let (_connection, mut send, mut recv) = open_scripted_session(&attacker, peer_victim).await;
    client
        .session_status_probe
        .wait_for(
            peer_attacker.as_bytes(),
            SessionStatus::Connected {
                relayed: false,
                remote_address: String::new(),
            },
        )
        .await;

    let offer = ScriptedControl::Hello {
        ringtone: None,
        sample_rate: DEFAULT_SAMPLE_RATE,
        codec_enabled: true,
        vbr: true,
        residual_bits: 5.0,
        room_hash: None,
        offer_id: REPLAYED_OFFER_ID,
    };

    // First call: the victim is prompted, accepts, and the call connects.
    send_scripted_control(&mut send, offer.clone()).await;
    accept_probe.wait_opened().await;
    assert_eq!(
        open_input_count(&device_probe),
        0,
        "the microphone must stay closed while the accept prompt is open"
    );
    accept_probe.accept();
    accept_probe.wait_accepted().await;
    assert_eq!(
        read_scripted_control_tag(&mut recv).await,
        CONTROL_HELLO_ACK,
        "the accepted first offer must be answered with HelloAck"
    );
    wait_until("the first call to connect", || {
        count(&call_state_snapshot(&call_states), is_connected) >= 1
    })
    .await;
    wait_until("the first call to open the microphone", || {
        open_input_count(&device_probe) >= 1
    })
    .await;

    // The attacker hangs up normally; the call ends and the call slot is idle again.
    send_scripted_control(
        &mut send,
        ScriptedControl::Goodbye {
            reason: GOODBYE_REASON_NONE,
        },
    )
    .await;
    wait_until("the first call to end by remote goodbye", || {
        count(&call_state_snapshot(&call_states), is_remote_call_ended) >= 1
    })
    .await;
    wait_for_slot_idle(&client, "attacker").await;
    let prompts_before_replay = accept_probe.opened.load(Relaxed);
    let connected_before_replay = count(&call_state_snapshot(&call_states), is_connected);
    let open_input_before_replay = open_input_count(&device_probe);
    assert_eq!(prompts_before_replay, 1);
    assert_eq!(connected_before_replay, 1);
    assert_eq!(open_input_before_replay, 1);

    // Replay: the identical Hello, same peer-chosen offer id, seconds after the
    // accepted call ended and with no further user interaction.
    send_scripted_control(&mut send, offer.clone()).await;

    // Security property: the replay must surface as a new accept prompt. Observe
    // whichever happens first so the failure text shows what the backend did.
    wait_until(
        "the replay to either prompt again or connect a second call",
        || {
            accept_probe.opened.load(Relaxed) >= 2
                || count(&call_state_snapshot(&call_states), is_connected) >= 2
        },
    )
    .await;
    // Give the prompt path a fair chance to show up before judging it.
    sleep(Duration::from_millis(500)).await;
    let states_after_replay = call_state_snapshot(&call_states);
    let prompts_after_replay = accept_probe.opened.load(Relaxed);
    let connected_after_replay = count(&states_after_replay, is_connected);
    let open_input_after_replay = open_input_count(&device_probe);
    let slot_after_replay = client
        .telepathy
        .call_slot()
        .snapshot()
        .expect("call slot snapshot should succeed");

    assert_eq!(
        prompts_after_replay, 2,
        "a replayed offer id after the accepted call ended must raise a fresh accept prompt; \
         the backend instead connected a second call without one: \
         connected_count={connected_after_replay} open_input_count={open_input_after_replay} \
         slot={slot_after_replay:?} states={states_after_replay:?}"
    );
    assert_eq!(
        connected_after_replay, 1,
        "no second call may connect before the replayed offer is accepted: states={states_after_replay:?}"
    );
    assert_eq!(
        open_input_after_replay, 1,
        "the microphone must not be reopened before the replayed offer is accepted"
    );

    client.telepathy.shutdown().await;
    attacker.close().await;
}
