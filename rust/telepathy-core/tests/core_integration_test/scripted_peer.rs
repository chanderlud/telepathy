//! A scripted session peer: the control protocol is crate-private, so tests
//! that need exact control over what a peer sends (and when) speak it directly
//! over the same Iroh ALPN and length-delimited stream as a real peer.
//!
//! [ScriptedPeer] also reads only when a test tells it to. What a real session
//! writes to it meanwhile stalls once the stream's flow-control window is full,
//! the way it would behind a slow or stalled network.
//!
//! [ScriptedControl] mirrors the wire layout of `ProtocolMessage` for the
//! control messages these tests exchange. Speedy encodes an enum as a `u32`
//! tag followed by the variant's fields in order, and a nested struct such as
//! `AudioHeader` as its fields in order, so the flattened variants below
//! encode and decode exactly as the real ones do.

use crate::common;
use futures_util::{SinkExt, StreamExt};
use iroh::endpoint::{
    ConnectOptions, Connection, QuicTransportConfig, RecvStream, SendStream, VarInt, presets,
};
use iroh::{Endpoint, EndpointAddr, PublicKey, RelayMap, RelayMode, SecretKey};
use speedy::{Readable, Writable};
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};

/// The session protocol identifier (`ALPN` in `internal.rs`).
pub(super) const SESSION_ALPN: &[u8] = b"telepathy/session/3";

/// The `KeepAlive` tag, which every reader below skips.
const CONTROL_KEEP_ALIVE: u32 = 6;
const CONTROL_HELLO: u32 = 0;
const CONTROL_HELLO_ACK: u32 = 1;
const CONTROL_GOODBYE: u32 = 4;
const CONTROL_CHAT: u32 = 5;
/// `GoodbyeReason::None`, the reason of a plain hang-up.
const GOODBYE_NONE: u32 = 3;
/// Larger than the session frame limit, so a scripted peer can read any frame.
const MAX_FRAME_LENGTH: usize = 16 * 1024 * 1024;
const READ_BOUND: Duration = Duration::from_secs(15);

/// Why a callee rejected an offer (`RejectReason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Readable, Writable)]
pub(super) enum ScriptedRejectReason {
    #[speedy(tag = 0)]
    Declined,
    #[speedy(tag = 1)]
    Unanswered,
}

#[derive(Clone, Debug, PartialEq, Readable, Writable)]
pub(super) struct ScriptedAttachment {
    pub(super) name: String,
    pub(super) data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Readable, Writable)]
pub(super) enum ScriptedControl {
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
    #[speedy(tag = 1)]
    HelloAck {
        sample_rate: u32,
        codec_enabled: bool,
        vbr: bool,
        residual_bits: f64,
        offer_id: u64,
    },
    #[speedy(tag = 2)]
    Reject {
        offer_id: u64,
        reason: ScriptedRejectReason,
    },
    #[speedy(tag = 3)]
    Busy { offer_id: u64 },
    /// `reason` is the `GoodbyeReason` tag.
    #[speedy(tag = 4)]
    Goodbye { reason: u32 },
    #[speedy(tag = 5)]
    Chat {
        text: String,
        attachments: Vec<ScriptedAttachment>,
    },
    #[speedy(tag = 6)]
    KeepAlive,
    #[speedy(tag = 8)]
    Withdraw { offer_id: u64 },
}

impl ScriptedControl {
    /// A valid direct-call offer with no ringtone.
    pub(super) fn hello(offer_id: u64) -> Self {
        Self::Hello {
            ringtone: None,
            sample_rate: 48_000,
            codec_enabled: true,
            vbr: true,
            residual_bits: 5.0,
            room_hash: None,
            offer_id,
        }
    }

    /// A valid acceptance of `offer_id`.
    pub(super) fn hello_ack(offer_id: u64) -> Self {
        Self::HelloAck {
            sample_rate: 48_000,
            codec_enabled: true,
            vbr: true,
            residual_bits: 5.0,
            offer_id,
        }
    }
}

pub(super) type ScriptedSend = FramedWrite<SendStream, LengthDelimitedCodec>;
pub(super) type ScriptedRecv = FramedRead<RecvStream, LengthDelimitedCodec>;

fn codec() -> LengthDelimitedCodec {
    LengthDelimitedCodec::builder()
        .length_field_type::<u64>()
        .max_frame_length(MAX_FRAME_LENGTH)
        .new_codec()
}

/// Binds a scripted peer endpoint that speaks `alpn`.
pub(super) async fn bind_scripted_peer_with_alpn(
    relays: &RelayMap,
    key: SecretKey,
    alpn: &[u8],
) -> Endpoint {
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    provider.kx_groups = vec![
        rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768,
        rustls::crypto::aws_lc_rs::kx_group::X25519,
    ];
    Endpoint::builder(presets::Empty)
        .secret_key(key)
        .crypto_provider(Arc::new(provider))
        .alpns(vec![alpn.to_vec()])
        .relay_mode(RelayMode::Custom(relays.clone()))
        .ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify())
        .address_lookup(common::shared_address_lookup().clone())
        // Loopback alone, like the clients (`in_process_network_config`).
        .clear_ip_transports()
        .bind_addr((Ipv4Addr::LOCALHOST, 0))
        .expect("a loopback bind address")
        .bind()
        .await
        .expect("bind the scripted peer")
}

pub(super) async fn bind_scripted_peer(relays: &RelayMap, key: SecretKey) -> Endpoint {
    bind_scripted_peer_with_alpn(relays, key, SESSION_ALPN).await
}

/// Opens a control stream to `peer` as the dialer and sends the `KeepAlive`
/// a real session starts with.
pub(super) async fn open_scripted_session(
    endpoint: &Endpoint,
    peer: impl Into<EndpointAddr>,
) -> (Connection, ScriptedSend, ScriptedRecv) {
    open_scripted_session_with(endpoint, peer, ScriptedControl::KeepAlive).await
}

/// Opens a control stream to `peer` as the dialer with `first` as its first message.
pub(super) async fn open_scripted_session_with(
    endpoint: &Endpoint,
    peer: impl Into<EndpointAddr>,
    first: ScriptedControl,
) -> (Connection, ScriptedSend, ScriptedRecv) {
    connect_scripted_session(endpoint, peer, first, QuicTransportConfig::default()).await
}

/// Like [open_scripted_session], but the peer can write only `window` bytes of the
/// control stream ahead of what the test has read.
pub(super) async fn open_scripted_session_with_window(
    endpoint: &Endpoint,
    peer: PublicKey,
    window: u32,
) -> (Connection, ScriptedSend, ScriptedRecv) {
    let config = QuicTransportConfig::builder()
        .stream_receive_window(VarInt::from_u32(window))
        .build();
    connect_scripted_session(endpoint, peer, ScriptedControl::KeepAlive, config).await
}

async fn connect_scripted_session(
    endpoint: &Endpoint,
    peer: impl Into<EndpointAddr>,
    first: ScriptedControl,
    config: QuicTransportConfig,
) -> (Connection, ScriptedSend, ScriptedRecv) {
    tokio::time::timeout(Duration::from_secs(15), async {
        let options = ConnectOptions::new().with_transport_config(config);
        let connection = endpoint
            .connect_with_opts(peer, SESSION_ALPN, options)
            .await
            .unwrap()
            .await
            .unwrap();
        let (send, recv) = open_scripted_stream(&connection, first).await;
        (connection, send, recv)
    })
    .await
    .expect("open a scripted control stream")
}

/// Opens the control stream on a connection the test dialed, with `first` as its first
/// message. A real session starts with a `KeepAlive`.
pub(super) async fn open_scripted_stream(
    connection: &Connection,
    first: ScriptedControl,
) -> (ScriptedSend, ScriptedRecv) {
    let (send, recv) = connection.open_bi().await.unwrap();
    let mut send = FramedWrite::new(send, codec());
    send_scripted_control(&mut send, first).await;
    (send, FramedRead::new(recv, codec()))
}

/// Accepts the control stream a real dialer opens on `connection`.
pub(super) async fn accept_scripted_stream(
    connection: &Connection,
) -> (ScriptedSend, ScriptedRecv) {
    let (send, recv) = tokio::time::timeout(Duration::from_secs(5), connection.accept_bi())
        .await
        .expect("the dialer must open its session stream")
        .expect("accept the dialer's session stream");
    (
        FramedWrite::new(send, codec()),
        FramedRead::new(recv, codec()),
    )
}

pub(super) async fn send_scripted_control(send: &mut ScriptedSend, message: ScriptedControl) {
    send.send(tokio_util::bytes::Bytes::from(
        message.write_to_vec().unwrap(),
    ))
    .await
    .expect("send a scripted control message");
}

/// Reads the next control message other than `KeepAlive`, within `within`.
pub(super) async fn read_scripted_control_within(
    recv: &mut ScriptedRecv,
    within: Duration,
) -> Option<ScriptedControl> {
    tokio::time::timeout(within, async {
        loop {
            let frame = recv
                .next()
                .await
                .expect("control frame")
                .expect("read control frame");
            let tag = u32::from_le_bytes(frame[..4].try_into().unwrap());
            if tag == CONTROL_KEEP_ALIVE {
                continue;
            }
            return ScriptedControl::read_from_buffer(&frame[..]).unwrap_or_else(|error| {
                panic!("decode a control message with tag {tag}: {error}")
            });
        }
    })
    .await
    .ok()
}

/// Reads the next control message other than `KeepAlive`.
pub(super) async fn read_scripted_control(recv: &mut ScriptedRecv) -> ScriptedControl {
    read_scripted_control_within(recv, Duration::from_secs(5))
        .await
        .expect("receive a control message other than KeepAlive")
}

/// One control frame a [ScriptedPeer] read, keep-alives skipped.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum ScriptedFrame {
    Hello,
    HelloAck,
    Goodbye,
    Chat(String),
    Other(u32),
}

/// A dialing scripted peer that reads only when a test asks it to.
pub(super) struct ScriptedPeer {
    _endpoint: Endpoint,
    connection: Connection,
    send: ScriptedSend,
    recv: ScriptedRecv,
    /// The `offer_id` of the last `Hello` read, which an acceptance names.
    last_offer: Option<u64>,
}

impl ScriptedPeer {
    /// Dials `peer` as `key` and opens the session's control stream, which a
    /// real dialer starts with a keep-alive.
    pub(super) async fn dial(relays: &RelayMap, key: SecretKey, peer: PublicKey) -> Self {
        let endpoint = bind_scripted_peer(relays, key).await;
        let (connection, send, recv) = open_scripted_session(&endpoint, peer).await;
        Self {
            _endpoint: endpoint,
            connection,
            send,
            recv,
            last_offer: None,
        }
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
                    CONTROL_KEEP_ALIVE => continue,
                    CONTROL_HELLO => {
                        let ScriptedControl::Hello { offer_id, .. } =
                            ScriptedControl::read_from_buffer(&frame[..])
                                .expect("decode a call offer")
                        else {
                            unreachable!("tag 0 is Hello");
                        };
                        self.last_offer = Some(offer_id);
                        ScriptedFrame::Hello
                    }
                    CONTROL_HELLO_ACK => ScriptedFrame::HelloAck,
                    CONTROL_GOODBYE => ScriptedFrame::Goodbye,
                    CONTROL_CHAT => {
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
        let offer_id = self.last_offer.expect("the offer named its id");
        send_scripted_control(&mut self.send, ScriptedControl::hello_ack(offer_id)).await;
    }

    /// Withdraws an offer it never made, which a real peer only logs.
    pub(super) async fn withdraw_unknown_offer(&mut self, offer_id: u64) {
        self.send(ScriptedControl::Withdraw { offer_id }).await;
    }

    pub(super) async fn send(&mut self, message: ScriptedControl) {
        send_scripted_control(&mut self.send, message).await;
    }

    /// Sends a control frame that no message decodes from.
    pub(super) async fn send_malformed_frame(&mut self) {
        self.send
            .send(tokio_util::bytes::Bytes::from_static(&[0xff; 4]))
            .await
            .expect("send a malformed control frame");
    }

    /// Sends an audio datagram that is too short to hold a sequence number.
    pub(super) async fn send_short_datagram(&self) {
        self.connection
            .send_datagram_wait(tokio_util::bytes::Bytes::from_static(&[0; 2]))
            .await
            .expect("send a short datagram");
    }

    /// Sends the audio keep-alive tag and a sequence floor of zero.
    pub(super) async fn send_audio_keep_alive(&self) {
        self.connection
            .send_datagram_wait(tokio_util::bytes::Bytes::from_static(&[1, 0, 0, 0, 0]))
            .await
            .expect("send an audio keep-alive");
    }

    /// Hangs up the current call.
    pub(super) async fn hang_up(&mut self) {
        send_scripted_control(
            &mut self.send,
            ScriptedControl::Goodbye {
                reason: GOODBYE_NONE,
            },
        )
        .await;
    }

    pub(super) fn close(&self) {
        self.connection.close(0u32.into(), b"scripted peer done");
    }
}
