use super::{
    InboundStreams, VIDEO_STREAM_CLOSED, VIDEO_STREAM_FAILED, VIDEO_STREAM_REFUSED, close_sender,
    media_codec, read_preamble, run_receiver, run_sender, write_preamble,
};
use crate::internal::ALPN;
use crate::internal::error::{Error as CoreError, ErrorKind as CoreErrorKind};
use crate::internal::video::platform::{Decoder, Device, Encoder, PlaybackConfig};
use crate::internal::video::{
    VIDEO_NEGOTIATION_TIMEOUT, VIDEO_PREAMBLE_MAX_LENGTH, VideoCodec, VideoMediaDescriptor,
    VideoPreamble, VideoSessionId, VideoWorkerStartup, encode_preamble,
};
use crate::types::RecordingConfig;
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use iroh::endpoint::{Connection, QuicTransportConfig, VarInt, presets};
use std::net::Ipv4Addr;
use std::time::Duration;
use tokio::io::{AsyncWriteExt, duplex};
use tokio::sync::oneshot;
use tokio::time::timeout;
use tokio_util::codec::{FramedRead, FramedWrite};
use tokio_util::sync::CancellationToken;

/// The largest media frame that released apps accept.
const LARGEST_FRAME: usize = 65_536;

struct IrohPair {
    client: iroh::Endpoint,
    server: iroh::Endpoint,
    outbound: Connection,
    inbound: Connection,
}

impl IrohPair {
    async fn connect() -> Self {
        Self::with_config(QuicTransportConfig::default()).await
    }

    async fn with_config(config: QuicTransportConfig) -> Self {
        // Loopback alone, so that the machine's other networks don't matter.
        let loopback = || {
            iroh::Endpoint::builder(presets::Minimal)
                .relay_mode(iroh::RelayMode::Disabled)
                .clear_ip_transports()
                .bind_addr((Ipv4Addr::LOCALHOST, 0))
                .expect("a loopback address")
        };
        let server = loopback()
            .transport_config(config)
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .expect("server endpoint binds");
        let client = loopback().bind().await.expect("client endpoint binds");
        let (outbound, inbound) = tokio::join!(client.connect(server.addr(), ALPN), async {
            server.accept().await.unwrap().await
        });
        Self {
            client,
            server,
            outbound: outbound.expect("client connects"),
            inbound: inbound.expect("server accepts"),
        }
    }

    async fn close(self) {
        self.client.close().await;
        self.server.close().await;
    }
}

fn preamble(width: u32, height: u32) -> VideoPreamble {
    VideoPreamble::new(
        VideoSessionId::new(),
        VideoMediaDescriptor::display(VideoCodec::H264, width, height),
    )
}

fn playback() -> PlaybackConfig {
    PlaybackConfig::new(Decoder::H264, 1280, 720)
}

/// Accepts streams until one is identified, the way the call router does.
async fn identify(pair: &IrohPair, router: &mut InboundStreams) -> super::InboundStream {
    timeout(Duration::from_secs(5), async {
        loop {
            tokio::select! {
                stream = pair.inbound.accept_uni(), if router.can_read_more() => {
                    router.read(stream.expect("stream accepted"));
                }
                Some(identified) = router.next_identified(), if router.is_reading() => {
                    return identified;
                }
            }
        }
    })
    .await
    .expect("a preamble arrives")
}

#[tokio::test]
async fn preamble_round_trips_and_partial_preamble_is_unexpected_eof() {
    let (mut sender, mut receiver) = duplex(1024);
    let sent = preamble(1280, 720);
    write_preamble(&mut sender, sent).await.unwrap();
    assert_eq!(read_preamble(&mut receiver).await.unwrap(), sent);

    // Bytes after the last field are ignored.
    let mut longest = encode_preamble(&sent).unwrap();
    longest.resize(VIDEO_PREAMBLE_MAX_LENGTH, 0);
    sender.write_u16(longest.len() as u16).await.unwrap();
    sender.write_all(&longest).await.unwrap();
    assert_eq!(read_preamble(&mut receiver).await.unwrap(), sent);

    sender.write_all(&[0, 4, 1]).await.unwrap();
    drop(sender);
    assert_eq!(
        read_preamble(&mut receiver).await.unwrap_err().kind(),
        std::io::ErrorKind::UnexpectedEof
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn oversized_preamble_and_media_frames_fail_on_real_streams() {
    let pair = IrohPair::connect().await;
    let mut oversized = pair.outbound.open_uni().await.unwrap();
    oversized
        .write_u16((VIDEO_PREAMBLE_MAX_LENGTH + 1) as u16)
        .await
        .unwrap();
    let mut stream = pair.inbound.accept_uni().await.unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), read_preamble(&mut stream))
            .await
            .expect("oversized length is rejected before the body arrives")
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::InvalidData
    );

    let mut media = pair.outbound.open_uni().await.unwrap();
    media.write_u32((LARGEST_FRAME + 1) as u32).await.unwrap();
    media.finish().unwrap();
    let mut frames = FramedRead::new(pair.inbound.accept_uni().await.unwrap(), media_codec());
    assert!(frames.next().await.expect("frame header arrives").is_err());

    let full = pair.outbound.clone();
    let writer = tokio::spawn(async move {
        let mut frames = FramedWrite::new(full.open_uni().await.unwrap(), media_codec());
        frames
            .send(Bytes::from(vec![0x5A; LARGEST_FRAME]))
            .await
            .unwrap();
        frames.into_inner().finish().unwrap();
    });
    let mut frames = FramedRead::new(pair.inbound.accept_uni().await.unwrap(), media_codec());
    assert_eq!(frames.next().await.unwrap().unwrap().len(), LARGEST_FRAME);
    writer.await.unwrap();
    pair.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn late_stream_from_an_earlier_session_is_refused_without_failing_the_waiting_one() {
    let pair = IrohPair::connect().await;
    let mut router = InboundStreams::new();
    let earlier = preamble(1920, 1080);
    let current = preamble(1920, 1080);
    let waiting = router.expect(current.session_id());

    // The earlier session's stream reaches the receiver first, as it would after a timeout.
    let mut late = pair.outbound.open_uni().await.unwrap();
    write_preamble(&mut late, earlier).await.unwrap();
    let identified = identify(&pair, &mut router).await;
    router.route(identified);
    let mut fresh = pair.outbound.open_uni().await.unwrap();
    write_preamble(&mut fresh, current).await.unwrap();
    let identified = identify(&pair, &mut router).await;
    router.route(identified);

    let (routed, _stream) = timeout(Duration::from_secs(2), waiting)
        .await
        .unwrap()
        .expect("the waiting session receives its own stream");
    assert_eq!(routed, current);
    assert_eq!(
        timeout(Duration::from_secs(2), late.stopped())
            .await
            .unwrap()
            .unwrap(),
        Some(VIDEO_STREAM_REFUSED)
    );
    pair.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unreadable_preamble_is_refused() {
    let pair = IrohPair::connect().await;
    let mut router = InboundStreams::new();
    let mut garbage = pair.outbound.open_uni().await.unwrap();
    garbage.write_u16(3).await.unwrap();
    garbage.write_all(&[0xFF, 0xFE, 0xFD]).await.unwrap();
    router.read(pair.inbound.accept_uni().await.unwrap());

    assert!(router.next_identified().await.is_none());
    assert_eq!(
        timeout(Duration::from_secs(2), garbage.stopped())
            .await
            .unwrap()
            .unwrap(),
        Some(VIDEO_STREAM_REFUSED)
    );
    pair.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn receiver_fails_startup_when_the_routed_descriptor_differs() {
    let pair = IrohPair::connect().await;
    let expected = preamble(1920, 1080);
    let different = VideoPreamble::new(
        expected.session_id(),
        VideoMediaDescriptor::display(VideoCodec::Hevc, 1920, 1080),
    );
    let mut stream = pair.outbound.open_uni().await.unwrap();
    write_preamble(&mut stream, different).await.unwrap();
    let mut received = pair.inbound.accept_uni().await.unwrap();
    let read = read_preamble(&mut received).await.unwrap();
    let (route, routed) = oneshot::channel();
    route.send((read, received)).unwrap();
    let (startup, observed) = oneshot::channel();

    let result = run_receiver(
        routed,
        expected,
        playback(),
        &CancellationToken::new(),
        startup,
    )
    .await;

    assert!(result.is_err());
    assert_eq!(observed.await.unwrap(), VideoWorkerStartup::Failed);
    assert_eq!(
        timeout(Duration::from_secs(2), stream.stopped())
            .await
            .unwrap()
            .unwrap(),
        Some(VIDEO_STREAM_FAILED)
    );
    pair.close().await;
}

#[tokio::test]
async fn cancelled_receiver_stops_waiting_for_its_stream() {
    let (_route, routed) = oneshot::channel();
    let cancellation = CancellationToken::new();
    let (startup, observed) = oneshot::channel();
    let receiver = run_receiver(
        routed,
        preamble(1280, 720),
        playback(),
        &cancellation,
        startup,
    );
    tokio::pin!(receiver);
    assert!(futures_util::poll!(&mut receiver).is_pending());

    cancellation.cancel();

    timeout(Duration::from_secs(2), receiver)
        .await
        .expect("cancelled receiver exits")
        .expect("cancellation is a clean shutdown");
    assert_eq!(observed.await.unwrap(), VideoWorkerStartup::Failed);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_sender_resets_a_preamble_the_peer_cannot_accept() {
    let pair = IrohPair::with_config(
        QuicTransportConfig::builder()
            .stream_receive_window(VarInt::from_u32(3))
            .build(),
    )
    .await;
    let cancellation = CancellationToken::new();
    let (startup, observed) = oneshot::channel();
    let worker = tokio::spawn({
        let connection = pair.outbound.clone();
        let cancellation = cancellation.clone();
        async move {
            let config = RecordingConfig {
                encoder: Encoder::Libx264,
                device: Device::GdiGrab,
                bitrate: 2_000_000,
                framerate: 30,
                height: Some(720),
            };
            run_sender(
                &connection,
                preamble(1280, 720),
                config,
                &cancellation,
                startup,
            )
            .await
        }
    });
    let mut stream = timeout(Duration::from_secs(5), pair.inbound.accept_uni())
        .await
        .unwrap()
        .unwrap();
    let mut first = [0; 1];
    tokio::io::AsyncReadExt::read_exact(&mut stream, &mut first)
        .await
        .expect("the sender starts writing its preamble");

    cancellation.cancel();

    timeout(Duration::from_secs(2), worker)
        .await
        .expect("a blocked sender observes cancellation")
        .unwrap()
        .expect("cancellation is a clean shutdown");
    assert_eq!(observed.await.unwrap(), VideoWorkerStartup::Failed);
    assert!(matches!(
        timeout(Duration::from_secs(2), stream.read_to_end(64)).await.unwrap(),
        Err(iroh::endpoint::ReadToEndError::Read(iroh::endpoint::ReadError::Reset(code)))
            if code == VIDEO_STREAM_FAILED
    ));
    pair.close().await;
}

/// Writes media until the receiver stops the stream, then closes it like a sender worker.
async fn sender_outcome_after_receiver_stops(code: VarInt) -> Result<(), CoreError> {
    let pair = IrohPair::connect().await;
    let mut frames = FramedWrite::new(pair.outbound.open_uni().await.unwrap(), media_codec());
    frames
        .send(Bytes::from_static(b"first frame of the shared screen"))
        .await
        .unwrap();
    let mut received = pair.inbound.accept_uni().await.unwrap();
    received.stop(code).unwrap();
    let failure = timeout(Duration::from_secs(5), async {
        loop {
            if let Err(error) = frames.send(Bytes::from(vec![7; 4096])).await {
                return error;
            }
        }
    })
    .await
    .expect("the stopped stream rejects writes");
    let outcome = close_sender(
        frames.into_inner(),
        Err(CoreErrorKind::Io(failure).into()),
        &CancellationToken::new(),
    );
    pair.close().await;
    outcome
}

#[tokio::test(flavor = "multi_thread")]
async fn receiver_closing_cleanly_is_a_clean_end_for_the_sender() {
    assert!(
        sender_outcome_after_receiver_stops(VIDEO_STREAM_CLOSED)
            .await
            .is_ok()
    );
    assert!(
        sender_outcome_after_receiver_stops(VIDEO_STREAM_FAILED)
            .await
            .is_err()
    );
}

/// A reset makes the receiver drop media that has not arrived yet, and report a failure.
#[tokio::test(flavor = "multi_thread")]
async fn a_share_that_is_over_or_stopped_finishes_its_stream() {
    let pair = IrohPair::connect().await;
    let interrupted = || Err(CoreErrorKind::Io(std::io::ErrorKind::Interrupted.into()).into());
    let stopped = CancellationToken::new();
    stopped.cancel();
    for (result, cancellation) in [(Ok(()), CancellationToken::new()), (interrupted(), stopped)] {
        let mut stream = pair.outbound.open_uni().await.unwrap();
        stream.write_all(b"the last frame").await.unwrap();
        let mut received = pair.inbound.accept_uni().await.unwrap();

        let was_ok = result.is_ok();
        assert_eq!(close_sender(stream, result, &cancellation).is_ok(), was_ok);

        let media = timeout(Duration::from_secs(5), received.read_to_end(64)).await;
        assert_eq!(media.unwrap().unwrap(), b"the last frame");
    }
    pair.close().await;
}

/// A silent stream costs a slot until it is refused, so a peer that opens many holds up only
/// its own shares.
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_occupies_only_a_few_slots_with_unfinished_preambles() {
    let pair = IrohPair::connect().await;
    let mut router = InboundStreams::new();
    let mut unfinished = Vec::new();
    for _ in 0..6 {
        let mut stream = pair.outbound.open_uni().await.unwrap();
        // The length of a preamble, and then only its first byte.
        stream.write_all(&[0, 37, 1]).await.unwrap();
        unfinished.push(stream);
    }
    for slot in 0..4 {
        assert!(router.can_read_more(), "slot {slot}");
        router.read(pair.inbound.accept_uni().await.unwrap());
    }
    assert!(!router.can_read_more());
    assert!(router.is_reading());

    unfinished[0].reset(VIDEO_STREAM_FAILED).unwrap();
    let identified = router.next_identified();
    assert!(
        timeout(Duration::from_millis(500), identified)
            .await
            .is_err(),
        "a stream that was reset names no session"
    );

    assert!(router.can_read_more(), "the reset stream freed its slot");
    pair.close().await;
}

#[tokio::test]
async fn a_stream_that_never_sends_its_preamble_is_refused() {
    let pair = IrohPair::connect().await;
    let mut router = InboundStreams::new();
    let mut silent = pair.outbound.open_uni().await.unwrap();
    silent.write_all(&[0]).await.unwrap();
    router.read(pair.inbound.accept_uni().await.unwrap());

    // Time only advances while every task waits, so this takes no real time.
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    assert!(router.next_identified().await.is_none());
    let waited = started.elapsed();
    tokio::time::resume();

    assert!(waited >= VIDEO_NEGOTIATION_TIMEOUT, "{waited:?}");
    assert!(!router.is_reading());
    assert_eq!(
        timeout(Duration::from_secs(5), silent.stopped())
            .await
            .unwrap()
            .unwrap(),
        Some(VIDEO_STREAM_REFUSED)
    );
    pair.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sessions_that_wait_together_each_get_their_own_stream_once() {
    let pair = IrohPair::connect().await;
    let mut router = InboundStreams::new();
    let (first, second) = (preamble(1280, 720), preamble(640, 360));
    let waiting = [first, second].map(|preamble| router.expect(preamble.session_id()));
    drop(router.expect(VideoSessionId::new()));
    let mut streams = Vec::new();
    for sent in [second, first, first] {
        let mut stream = pair.outbound.open_uni().await.unwrap();
        write_preamble(&mut stream, sent).await.unwrap();
        streams.push(stream);
        let identified = identify(&pair, &mut router).await;
        router.route(identified);
    }

    for (waiting, sent) in waiting.into_iter().zip([first, second]) {
        assert_eq!(waiting.await.unwrap().0, sent);
    }
    assert_eq!(
        timeout(Duration::from_secs(5), streams[2].stopped())
            .await
            .unwrap()
            .unwrap(),
        Some(VIDEO_STREAM_REFUSED),
        "a session has one stream"
    );
    pair.close().await;
}
