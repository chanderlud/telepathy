//! A scripted session peer: it speaks just enough of the session control
//! protocol to take part in a direct call, and reads only when a test tells it
//! to. A real controller that writes to it while it does not read blocks on the
//! stream's flow control, the way it would behind a slow or stalled network.
//! Tests use that to hold a call controller between two events.
//!
//! The control protocol is crate-private, so the messages are mirrored here
//! (see the scripted peers in `call_lifecycle.rs` and `race_audit_session.rs`).
use super::common::shared_address_lookup;
use futures_util::{SinkExt, StreamExt};
use iroh::endpoint::{Connection, RecvStream, SendStream, presets};
use iroh::{Endpoint, PublicKey, RelayMap, RelayMode, SecretKey};
use speedy::Writable;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;
use tokio_util::bytes::Bytes;
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};

const SESSION_ALPN: &[u8] = b"telepathy/session/2";
/// Larger than the session frame limit, so the peer can read any frame.
const MAX_FRAME_LENGTH: usize = 16 * 1024 * 1024;
const READ_BOUND: Duration = Duration::from_secs(15);

const TAG_HELLO: u32 = 0;
const TAG_HELLO_ACK: u32 = 1;
const TAG_GOODBYE: u32 = 4;
const TAG_CHAT: u32 = 5;
const TAG_KEEP_ALIVE: u32 = 6;
/// `GoodbyeReason::None`, the reason of a plain hang-up.
const GOODBYE_NONE: u32 = 3;

#[derive(Writable)]
enum ScriptedMessage {
    #[speedy(tag = 1)]
    HelloAck {
        sample_rate: u32,
        codec_enabled: bool,
        vbr: bool,
        residual_bits: f64,
    },
    #[speedy(tag = 4)]
    Goodbye { reason: u32 },
    #[speedy(tag = 6)]
    KeepAlive,
}

/// One control frame the scripted peer read, keep-alives skipped.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum ScriptedFrame {
    Hello,
    HelloAck,
    Goodbye,
    Chat(String),
    Other(u32),
}

pub(super) struct ScriptedPeer {
    _endpoint: Endpoint,
    connection: Connection,
    send: FramedWrite<SendStream, LengthDelimitedCodec>,
    recv: FramedRead<RecvStream, LengthDelimitedCodec>,
}

impl ScriptedPeer {
    /// Dials `peer` as `key` and opens the session's control stream, which a
    /// real dialer starts with a keep-alive.
    pub(super) async fn dial(relays: &RelayMap, key: SecretKey, peer: PublicKey) -> Self {
        let endpoint = bind(relays, key).await;
        let (connection, send, recv) = timeout(READ_BOUND, async {
            let connection = endpoint.connect(peer, SESSION_ALPN).await.unwrap();
            let (send, recv) = connection.open_bi().await.unwrap();
            (connection, send, recv)
        })
        .await
        .expect("open a scripted control stream");
        let codec = LengthDelimitedCodec::builder()
            .length_field_type::<u64>()
            .max_frame_length(MAX_FRAME_LENGTH)
            .to_owned();
        let mut peer = Self {
            _endpoint: endpoint,
            connection,
            send: codec.new_write(send),
            recv: codec.new_read(recv),
        };
        peer.write(ScriptedMessage::KeepAlive).await;
        peer
    }

    /// Reads the next control frame, skipping keep-alives.
    pub(super) async fn next_frame(&mut self) -> ScriptedFrame {
        timeout(READ_BOUND, async {
            loop {
                let frame = self
                    .recv
                    .next()
                    .await
                    .expect("the control stream stays open")
                    .expect("read a control frame");
                let tag = u32::from_le_bytes(frame[..4].try_into().unwrap());
                return match tag {
                    TAG_KEEP_ALIVE => continue,
                    TAG_HELLO => ScriptedFrame::Hello,
                    TAG_HELLO_ACK => ScriptedFrame::HelloAck,
                    TAG_GOODBYE => ScriptedFrame::Goodbye,
                    TAG_CHAT => {
                        let length = u32::from_le_bytes(frame[4..8].try_into().unwrap()) as usize;
                        ScriptedFrame::Chat(
                            String::from_utf8(frame[8..8 + length].to_vec()).unwrap(),
                        )
                    }
                    other => ScriptedFrame::Other(other),
                };
            }
        })
        .await
        .expect("the real peer writes a control frame")
    }

    /// Answers the next frame, which must be a call offer, by accepting it.
    pub(super) async fn accept_call(&mut self) {
        assert_eq!(
            self.next_frame().await,
            ScriptedFrame::Hello,
            "expected a call offer"
        );
        self.write(ScriptedMessage::HelloAck {
            sample_rate: 48_000,
            codec_enabled: true,
            vbr: true,
            residual_bits: 5.0,
        })
        .await;
    }

    /// Hangs up the current call.
    pub(super) async fn hang_up(&mut self) {
        self.write(ScriptedMessage::Goodbye {
            reason: GOODBYE_NONE,
        })
        .await;
    }

    pub(super) fn close(&self) {
        self.connection.close(0u32.into(), b"scripted peer done");
    }

    async fn write(&mut self, message: ScriptedMessage) {
        self.send
            .send(Bytes::from(message.write_to_vec().unwrap()))
            .await
            .expect("send a scripted control message");
    }
}

async fn bind(relays: &RelayMap, key: SecretKey) -> Endpoint {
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
        .address_lookup(shared_address_lookup().clone())
        .bind()
        .await
        .expect("bind the scripted peer")
}
