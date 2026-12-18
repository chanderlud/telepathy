//! Network race audit (2026-12-18), scope `session`: idle dispatch, deferred
//! candidates, negotiation and the session worker's relationship to manager
//! teardown. Each test reproduces one finding documented in
//! `docs/findings/2026-12-18-network-race-audit/session.md` and FAILS on the
//! code it was written against.

use super::common;
use super::common::{
    CallEndedPark, DEFAULT_SAMPLE_RATE, PendingAcceptProbe, assert_call_slot_idle, build_client,
    build_client_with_accept_probe, build_client_with_call_ended_park, call_state_snapshot,
    init_test_tracing, shared_relay_map, wait_for_connected, wait_for_log_line, wait_for_sessions,
    wait_for_slot_idle,
};
use futures_util::SinkExt;
use iroh::endpoint::{Connection, RecvStream, SendStream, presets};
use iroh::{Endpoint, PublicKey, RelayMap, RelayMode, SecretKey};
use speedy::Writable;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::Contact;
use telepathy_core::types::{CallState, CodecConfig, SessionStatus};
use tokio::time::{Instant, sleep};
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};

/// The caller's negotiation deadline (`HELLO_TIMEOUT` in `internal.rs`). A
/// caller that hears nothing by then reports `hello_ack_timeout` and writes
/// nothing to the callee.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

fn mock_host() -> MockAudioHost<MockAudioInput, MockAudioOutput> {
    MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    )
}

/// Polls `condition` until it holds or `within` elapses; returns whether it held.
async fn holds_within(mut condition: impl FnMut() -> bool, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        sleep(Duration::from_millis(50)).await;
    }
}

// The session control protocol is crate-private. Script only the messages these
// tests need, over the same Iroh ALPN and length-delimited stream as a real peer
// (mirrors the scripted peer in `call_lifecycle.rs`).
const SESSION_ALPN: &[u8] = b"telepathy/session/2";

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

/// Opens a control stream to `peer` as the dialer and sends the `KeepAlive` a
/// real session starts with.
async fn open_scripted_session(
    endpoint: &Endpoint,
    peer: PublicKey,
) -> (
    Connection,
    FramedWrite<SendStream, LengthDelimitedCodec>,
    FramedRead<RecvStream, LengthDelimitedCodec>,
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
    send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
    message: ScriptedControl,
) {
    send.send(tokio_util::bytes::Bytes::from(
        message.write_to_vec().unwrap(),
    ))
    .await
    .expect("send a scripted control message");
}

fn scripted_hello(offer_id: u64) -> ScriptedControl {
    ScriptedControl::Hello {
        ringtone: None,
        sample_rate: 48_000,
        codec_enabled: true,
        vbr: true,
        residual_bits: 5.0,
        room_hash: None,
        offer_id,
    }
}

/// session-1: A `Hello` that reaches a parked (deferred) collision candidate
/// while the predecessor session is idle is buffered rather than answered. The
/// candidate only promotes once the predecessor finishes, which can be long
/// after the caller's own `HELLO_TIMEOUT` expired, and the buffered offer is
/// then negotiated as if it were fresh: the user is prompted for a call the
/// caller abandoned, and accepting it opens a one-sided call (the caller's idle
/// session discards the `HelloAck` as unexpected).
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

    // B places a call on the replacement connection while the predecessor is
    // idle. The candidate buffers the offer instead of answering it.
    send_scripted_control(&mut candidate_send, scripted_hello(0x5a17_c0de_0001)).await;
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

    // The caller's own negotiation deadline elapses with no answer. A real
    // caller logs `hello_ack_timeout`, reports `CallEnded` locally and writes
    // nothing more, which is exactly what the scripted peer does: nothing.
    sleep(HELLO_TIMEOUT + Duration::from_secs(1)).await;

    // Only now does the predecessor die (QUIC idle timeout on a path the peer
    // left), which promotes the candidate and hands it the buffered offer.
    predecessor.close(0u32.into(), b"predecessor stopped");
    wait_for_log_line(
        &[
            "session_collision_candidate_promoted",
            &predecessor_id.to_string(),
        ],
        "the parked candidate must be promoted once the predecessor finishes",
    )
    .await;

    // Expected: the promoted session recognises the offer is older than the
    // caller's deadline and discards it (no prompt). Observed: the stale offer
    // is negotiated as fresh and the user is prompted.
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

/// Writes the `ringtone.sea` a caller loads with `send_custom_ringtone` enabled,
/// and restores whatever was there before when dropped.
struct RingtoneFile {
    path: PathBuf,
    previous: Option<Vec<u8>>,
}

impl RingtoneFile {
    fn install() -> Self {
        let path = PathBuf::from("ringtone.sea");
        let previous = std::fs::read(&path).ok();
        std::fs::write(&path, vec![0u8; 1024]).expect("write the test ringtone");
        Self { path, previous }
    }
}

impl Drop for RingtoneFile {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(bytes) => {
                let _ = std::fs::write(&self.path, bytes);
            }
            None => {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}

/// session-2: The callee's accept prompt expires after a plain `HELLO_TIMEOUT`
/// and tells the caller nothing. A caller that sent a custom ringtone waits
/// `HELLO_TIMEOUT + 10 s` for the answer, so once the callee's prompt has closed
/// the caller keeps ringing for another ten seconds into a prompt that no
/// longer exists, then reports "did not respond".
#[tokio::test(flavor = "multi_thread")]
async fn race_audit_session_caller_keeps_ringing_after_callee_prompt_expired() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let ringtone = RingtoneFile::install();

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
    client_a.telepathy.set_send_custom_ringtone(true);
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
    // B's prompt opens; B never answers it.
    tokio::time::timeout(Duration::from_secs(5), accept_probe.wait_opened())
        .await
        .expect("precondition: the callee's accept prompt opens");
    let prompt_opened_at = started.elapsed();
    // The caller loaded the ringtone before writing its `Hello`, so the file is
    // no longer needed. Remove it now rather than on unwind: a failing try can
    // abort while unwinding (the mock's expectation check panics on drop), and
    // a Drop guard would then never run.
    drop(ringtone);

    // The callee's prompt runs out (`sleep(HELLO_TIMEOUT)` in the incoming
    // negotiation) and is cancelled without a word to the caller.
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
    // The prompt is cancelled before the pending slot is released, so wait for
    // the release rather than sampling it.
    wait_for_slot_idle(&client_b, &contact_a.get_peer_id().to_string()).await;

    // Expected: the caller is told the offer is dead as soon as the callee's
    // prompt expires. Observed: the caller's negotiation keeps waiting for the
    // rest of its ringtone-extended deadline.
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

/// session-3: Session workers await frontend callbacks inline (`CallEnded` in
/// `call_handshake`, `Inactive` in `emit_inactive`) and the manager drain joins
/// every session worker before it closes the directory and endpoint. A
/// frontend that stops answering `call_state` therefore pins `shutdown()`:
/// the backend's own teardown never completes, the endpoint stays open and the
/// Dart `shutdown` future never resolves — the invariant the `Stopped` fix
/// (state_lifecycle-1) established for manager callbacks, broken on the session
/// worker path.
#[tokio::test(flavor = "multi_thread")]
async fn race_audit_session_shutdown_waits_for_parked_call_ended_callback() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("audit-shutdown-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("audit-shutdown-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_b = contact_b.get_peer_id();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let call_ended_park_a = CallEndedPark::new();

    let client_a = build_client_with_call_ended_park(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        mock_host(),
        call_states_a.clone(),
        call_ended_park_a.clone(),
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        mock_host(),
        call_states_b.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("client_a starts the call");
    wait_for_connected(&call_states_a, "audit shutdown: caller connected").await;

    // B hangs up: A's controller exits, the slot is released, and the terminal
    // `CallEnded` callback parks inside A's session worker.
    tokio::time::timeout(Duration::from_secs(15), client_b.telepathy.end_call())
        .await
        .expect("client_b end_call returns");
    tokio::time::timeout(
        Duration::from_secs(15),
        call_ended_park_a.wait_for_call_ended(),
    )
    .await
    .expect("client_a must reach the parked CallEnded callback");
    wait_for_slot_idle(&client_a, &peer_b.to_string()).await;
    assert_call_slot_idle(
        &client_a,
        "precondition: the slot is released while the CallEnded callback is parked",
    );

    // Expected: `shutdown()` completes without the frontend answering.
    // Observed: the manager drain joins the session worker, which is parked in
    // the callback, so `shutdown()` never returns.
    let shutdown_a = client_a.telepathy.shutdown();
    tokio::pin!(shutdown_a);
    let completed_within_bound = tokio::time::timeout(Duration::from_secs(5), &mut shutdown_a)
        .await
        .is_ok();
    // Let the parked callback go so a pinned shutdown can finish for cleanup
    // (a future that already completed must not be polled again).
    call_ended_park_a.release();
    let completed_after_release = if completed_within_bound {
        None
    } else {
        Some(
            tokio::time::timeout(Duration::from_secs(15), &mut shutdown_a)
                .await
                .is_ok(),
        )
    };
    client_b.telepathy.shutdown().await;

    assert!(
        completed_within_bound,
        "session-3: shutdown() waited on the parked CallEnded callback instead of completing \
         (the manager drain joins session workers, and the worker delivers call_state inline); \
         shutdown must not depend on the frontend answering; it did complete after the callback \
         was released: {completed_after_release:?}"
    );
}
