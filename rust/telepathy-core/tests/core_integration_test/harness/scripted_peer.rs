//! A session peer that speaks the crate-private control protocol. It reads only when a
//! test tells it to, so what a real session writes meanwhile stalls once the stream's
//! flow-control window is full.
//!
//! [ScriptedControl] must keep the wire layout of `ProtocolMessage`. Speedy encodes a
//! `u32` tag and then the fields in order, so nested structs can be flattened.

use crate::harness;
use futures_util::{SinkExt, StreamExt};
use iroh::endpoint::{
    ConnectOptions, Connection, QuicTransportConfig, RecvStream, SendStream, VarInt, presets,
};
use iroh::{Endpoint, EndpointAddr, PublicKey, RelayMap, RelayMode, SecretKey};
use speedy::{Readable, Writable};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;
use tokio_util::bytes::Bytes;
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};

/// The session protocol identifier (`ALPN` in `engine/mod.rs`).
pub(crate) const SESSION_ALPN: &[u8] = b"telepathy/session/4";

const CONTROL_KEEP_ALIVE: u32 = 6;

const CONTROL_HELLO: u32 = 0;

const CONTROL_HELLO_ACK: u32 = 1;

const CONTROL_GOODBYE: u32 = 4;

const CONTROL_CHAT: u32 = 5;

/// `GoodbyeReason::None`, the reason of a plain hang-up.
const GOODBYE_NONE: u32 = 3;

/// The tag of an audio keep-alive and the next sequence number.
const AUDIO_KEEP_ALIVE_LENGTH: usize = 5;

/// Larger than the session frame limit, so a scripted peer can read any frame.
const MAX_FRAME_LENGTH: usize = 16 * 1024 * 1024;

const READ_BOUND: Duration = Duration::from_secs(15);

pub(crate) type ScriptedSend = FramedWrite<SendStream, LengthDelimitedCodec>;

pub(crate) type ScriptedRecv = FramedRead<RecvStream, LengthDelimitedCodec>;

/// Why a callee rejected an offer (`RejectReason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Readable, Writable)]
pub(crate) enum ScriptedRejectReason {
    #[speedy(tag = 0)]
    Declined,
    #[speedy(tag = 1)]
    Unanswered,
}

#[derive(Clone, Debug, PartialEq, Readable, Writable)]
pub(crate) struct ScriptedAttachment {
    pub(crate) name: String,
    pub(crate) data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Readable, Writable)]
pub(crate) enum ScriptedControl {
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
    /// The fields of a `VideoEnvelope`.
    #[speedy(tag = 7)]
    Video {
        session_id: [u8; 16],
        revision: u8,
        opens_session: bool,
        body: Vec<u8>,
    },
    #[speedy(tag = 8)]
    Withdraw { offer_id: u64 },
    #[speedy(tag = 9)]
    AudioConfig {
        codec_enabled: bool,
        vbr: bool,
        residual_bits: f64,
    },
}

impl ScriptedControl {
    pub(crate) fn hello(offer_id: u64) -> Self {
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

    pub(crate) fn hello_ack(offer_id: u64) -> Self {
        Self::HelloAck {
            sample_rate: 48_000,
            codec_enabled: true,
            vbr: true,
            residual_bits: 5.0,
            offer_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ScriptedFrame {
    Hello,
    HelloAck,
    Goodbye,
    Chat(String),
    Other(u32),
}

pub(crate) struct ScriptedPeer {
    _endpoint: Endpoint,
    connection: Connection,
    send: ScriptedSend,
    recv: ScriptedRecv,
    /// The `offer_id` of the last `Hello` read, which an acceptance names.
    last_offer: Option<u64>,
}

impl ScriptedPeer {
    pub(crate) async fn dial(
        relays: &RelayMap,
        key: SecretKey,
        peer: impl Into<EndpointAddr>,
    ) -> Self {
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
    pub(crate) async fn next_frame(&mut self) -> ScriptedFrame {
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

    /// Reads the next control message other than `KeepAlive`, with all its fields.
    pub(crate) async fn next_control(&mut self) -> ScriptedControl {
        read_scripted_control(&mut self.recv).await
    }

    pub(crate) async fn accept_call(&mut self) {
        assert_eq!(
            self.next_frame().await,
            ScriptedFrame::Hello,
            "expected a call offer"
        );
        let offer_id = self.last_offer.expect("the offer named its id");
        send_scripted_control(&mut self.send, ScriptedControl::hello_ack(offer_id)).await;
    }

    /// Answers the last offer read with `Busy`.
    pub(crate) async fn refuse_offer_as_busy(&mut self) {
        let offer_id = self.last_offer.expect("an offer was read");
        self.send(ScriptedControl::Busy { offer_id }).await;
    }

    /// Withdraws an offer it never made, which a real peer only logs.
    pub(crate) async fn withdraw_unknown_offer(&mut self, offer_id: u64) {
        self.send(ScriptedControl::Withdraw { offer_id }).await;
    }

    pub(crate) async fn send(&mut self, message: ScriptedControl) {
        send_scripted_control(&mut self.send, message).await;
    }

    /// Sends a control frame that no message decodes from.
    pub(crate) async fn send_malformed_frame(&mut self) {
        self.send
            .send(tokio_util::bytes::Bytes::from_static(&[0xff; 4]))
            .await
            .expect("send a malformed control frame");
    }

    /// Sends an audio datagram that is too short to hold a sequence number.
    pub(crate) async fn send_short_datagram(&self) {
        self.send_datagram(Bytes::from_static(&[0; 2])).await;
    }

    /// Waits for the next frame of sound, skipping audio keep-alives.
    pub(crate) async fn next_sound(&self) -> Bytes {
        loop {
            let packet = self
                .connection
                .read_datagram()
                .await
                .expect("the connection stays open");
            if packet.len() != AUDIO_KEEP_ALIVE_LENGTH {
                return packet;
            }
        }
    }

    pub(crate) async fn send_datagram(&self, packet: Bytes) {
        self.connection
            .send_datagram_wait(packet)
            .await
            .expect("send an audio datagram");
    }

    /// Sends the audio keep-alive tag and a sequence floor of zero.
    pub(crate) async fn send_audio_keep_alive(&self) {
        self.send_datagram(Bytes::from_static(&[1, 0, 0, 0, 0]))
            .await;
    }

    pub(crate) async fn hang_up(&mut self) {
        send_scripted_control(
            &mut self.send,
            ScriptedControl::Goodbye {
                reason: GOODBYE_NONE,
            },
        )
        .await;
    }

    pub(crate) fn close(&self) {
        self.connection.close(0u32.into(), b"scripted peer done");
    }
}

fn codec() -> LengthDelimitedCodec {
    LengthDelimitedCodec::builder()
        .length_field_type::<u64>()
        .max_frame_length(MAX_FRAME_LENGTH)
        .new_codec()
}

pub(crate) async fn bind_scripted_peer_with_alpn(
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
        .address_lookup(harness::shared_address_lookup().clone())
        // Loopback alone, like the clients (`in_process_network_config`).
        .clear_ip_transports()
        .bind_addr((harness::loopback(), 0))
        .expect("a loopback bind address")
        .bind()
        .await
        .expect("bind the scripted peer")
}

pub(crate) async fn bind_scripted_peer(relays: &RelayMap, key: SecretKey) -> Endpoint {
    bind_scripted_peer_with_alpn(relays, key, SESSION_ALPN).await
}

/// Opens a control stream to `peer` as the dialer and sends the `KeepAlive`
/// a real session starts with.
pub(crate) async fn open_scripted_session(
    endpoint: &Endpoint,
    peer: impl Into<EndpointAddr>,
) -> (Connection, ScriptedSend, ScriptedRecv) {
    open_scripted_session_with(endpoint, peer, ScriptedControl::KeepAlive).await
}

pub(crate) async fn open_scripted_session_with(
    endpoint: &Endpoint,
    peer: impl Into<EndpointAddr>,
    first: ScriptedControl,
) -> (Connection, ScriptedSend, ScriptedRecv) {
    connect_scripted_session(endpoint, peer, first, QuicTransportConfig::default()).await
}

/// Like [open_scripted_session], but the peer can write only `window` bytes of the
/// control stream ahead of what the test has read.
pub(crate) async fn open_scripted_session_with_window(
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

/// A real session starts with a `KeepAlive`.
pub(crate) async fn open_scripted_stream(
    connection: &Connection,
    first: ScriptedControl,
) -> (ScriptedSend, ScriptedRecv) {
    let (send, recv) = connection.open_bi().await.unwrap();
    let mut send = FramedWrite::new(send, codec());
    send_scripted_control(&mut send, first).await;
    (send, FramedRead::new(recv, codec()))
}

pub(crate) async fn accept_scripted_stream(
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

pub(crate) async fn send_scripted_control(send: &mut ScriptedSend, message: ScriptedControl) {
    send.send(tokio_util::bytes::Bytes::from(
        message.write_to_vec().unwrap(),
    ))
    .await
    .expect("send a scripted control message");
}

/// Sends `message` over and over, frame by frame, until the peer closes the stream. The
/// reader on the other side then rarely finds the stream empty.
pub(crate) async fn write_without_pause(send: &mut ScriptedSend, message: ScriptedControl) {
    let frame = tokio_util::bytes::Bytes::from(message.write_to_vec().unwrap());
    while send.send(frame.clone()).await.is_ok() {}
}

/// Reads the next control message other than `KeepAlive`, within `within`.
pub(crate) async fn read_scripted_control_within(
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
pub(crate) async fn read_scripted_control(recv: &mut ScriptedRecv) -> ScriptedControl {
    read_scripted_control_within(recv, Duration::from_secs(5))
        .await
        .expect("receive a control message other than KeepAlive")
}
