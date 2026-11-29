use crate::internal::error::{Error as CoreError, ErrorKind as CoreErrorKind};
use crate::internal::video::platform;
use crate::internal::video::{
    VIDEO_MEDIA_MAX_FRAME_LENGTH, VIDEO_PREAMBLE_MAX_LENGTH, VideoPreamble, VideoProtocolError,
    VideoWorkerStartup, decode_preamble, encode_preamble,
};
use crate::types::RecordingConfig;
use iroh::endpoint::{Connection, VarInt};
use std::future::Future;
use std::io::{Error, ErrorKind, Result};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::oneshot;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until};
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};
use tokio_util::sync::CancellationToken;
#[cfg(target_family = "wasm")]
use wasmtimer::{std::Instant, tokio::sleep_until};

fn protocol_error(error: VideoProtocolError) -> Error {
    Error::new(
        ErrorKind::InvalidData,
        format!("invalid video transport data: {error:?}"),
    )
}

pub async fn write_preamble<W>(writer: &mut W, preamble: VideoPreamble) -> Result<()>
where
    W: AsyncWrite + Unpin,
{
    let bytes = encode_preamble(&preamble).map_err(protocol_error)?;
    let length = u16::try_from(bytes.len())
        .map_err(|_| Error::new(ErrorKind::InvalidInput, "video preamble exceeds u16 length"))?;
    writer.write_u16(length).await?;
    writer.write_all(&bytes).await
}

pub async fn read_preamble<R>(reader: &mut R) -> Result<VideoPreamble>
where
    R: AsyncRead + Unpin,
{
    let length = usize::from(reader.read_u16().await?);
    if length > VIDEO_PREAMBLE_MAX_LENGTH {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "video preamble exceeds limit",
        ));
    }
    let mut bytes = vec![0; length];
    reader.read_exact(&mut bytes).await?;
    decode_preamble(&bytes).map_err(protocol_error)
}

async fn negotiate<T, E: Into<Error>>(
    deadline: Instant,
    cancellation: &CancellationToken,
    operation: impl Future<Output = std::result::Result<T, E>>,
) -> Result<T> {
    if Instant::now() >= deadline {
        return Err(ErrorKind::TimedOut.into());
    }
    tokio::select! {
        biased;
        _ = cancellation.cancelled() => Err(Error::new(ErrorKind::Interrupted, "video transport cancelled")),
        _ = sleep_until(deadline) => Err(ErrorKind::TimedOut.into()),
        result = operation => result.map_err(Into::into),
    }
}

fn failed_startup(
    startup: oneshot::Sender<VideoWorkerStartup>,
    error: Error,
    cancellation: &CancellationToken,
) -> std::result::Result<(), CoreError> {
    let _ = startup.send(VideoWorkerStartup::Failed);
    if cancellation.is_cancelled() {
        Ok(())
    } else {
        Err(error.into())
    }
}

pub(crate) async fn run_sender(
    connection: &Connection,
    preamble: VideoPreamble,
    config: RecordingConfig,
    deadline: Instant,
    cancellation: &CancellationToken,
    startup: oneshot::Sender<VideoWorkerStartup>,
) -> std::result::Result<(), CoreError> {
    let mut stream = match negotiate(deadline, cancellation, connection.open_uni()).await {
        Ok(stream) => stream,
        Err(error) => return failed_startup(startup, error, cancellation),
    };
    if let Err(error) = negotiate(
        deadline,
        cancellation,
        write_preamble(&mut stream, preamble),
    )
    .await
    {
        let _ = stream.reset(VarInt::from_u32(1));
        return failed_startup(startup, error, cancellation);
    }
    let codec = LengthDelimitedCodec::builder()
        .max_frame_length(VIDEO_MEDIA_MAX_FRAME_LENGTH)
        .new_codec();
    let mut framed = FramedWrite::new(stream, codec);
    let result = platform::run_sender(&mut framed, cancellation, config, startup).await;
    let mut stream = framed.into_inner();
    if result.is_ok() || cancellation.is_cancelled() {
        let _ = stream.finish();
    } else {
        let _ = stream.reset(VarInt::from_u32(1));
    }
    result
}

pub(crate) async fn run_receiver(
    connection: &Connection,
    expected: VideoPreamble,
    playback: platform::PlaybackConfig,
    deadline: Instant,
    cancellation: &CancellationToken,
    startup: oneshot::Sender<VideoWorkerStartup>,
) -> std::result::Result<(), CoreError> {
    let mut stream = match negotiate(deadline, cancellation, connection.accept_uni()).await {
        Ok(stream) => stream,
        Err(error) => return failed_startup(startup, error, cancellation),
    };
    let preamble = match negotiate(deadline, cancellation, read_preamble(&mut stream)).await {
        Ok(preamble) => preamble,
        Err(error) => {
            let _ = stream.stop(VarInt::from_u32(1));
            return failed_startup(startup, error, cancellation);
        }
    };
    if preamble != expected {
        let _ = stream.stop(VarInt::from_u32(1));
        let _ = startup.send(VideoWorkerStartup::Failed);
        return Err(CoreErrorKind::TransportRecv.into());
    }
    let codec = LengthDelimitedCodec::builder()
        .max_frame_length(VIDEO_MEDIA_MAX_FRAME_LENGTH)
        .new_codec();
    let mut framed = FramedRead::new(stream, codec);
    let result = platform::run_receiver(&mut framed, cancellation, playback, startup).await;
    let mut stream = framed.into_inner();
    if result.is_err() && !cancellation.is_cancelled() {
        let _ = stream.stop(VarInt::from_u32(1));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{Instant, negotiate, read_preamble, run_receiver, write_preamble};
    use crate::internal::ALPN;
    use crate::internal::video::platform::{Decoder, PlaybackConfig};
    use crate::internal::video::{
        VIDEO_MEDIA_MAX_FRAME_LENGTH, VideoCodec, VideoControl, VideoMediaDescriptor, VideoPhase,
        VideoPreamble, VideoSessionId, VideoSlot, VideoTerminalReason, VideoWorkerStartup,
    };
    use bytes::Bytes;
    use futures_util::{SinkExt, StreamExt};
    use iroh::endpoint::Connection;
    use std::time::Duration;
    use tokio::io::duplex;
    use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};
    use tokio_util::sync::CancellationToken;

    async fn iroh_pair() -> (iroh::Endpoint, iroh::Endpoint, Connection, Connection) {
        iroh_pair_with_config(Default::default()).await
    }

    async fn iroh_pair_with_config(
        config: iroh::endpoint::QuicTransportConfig,
    ) -> (iroh::Endpoint, iroh::Endpoint, Connection, Connection) {
        use iroh::endpoint::presets;

        let server = iroh::Endpoint::builder(presets::N0)
            .relay_mode(iroh::RelayMode::Disabled)
            .transport_config(config)
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .expect("server endpoint binds");
        let client = iroh::Endpoint::builder(presets::N0)
            .relay_mode(iroh::RelayMode::Disabled)
            .bind()
            .await
            .expect("client endpoint binds");
        let server_addr = server.addr();
        let (outbound, inbound) = tokio::join!(client.connect(server_addr, ALPN), async {
            server
                .accept()
                .await
                .expect("server receives connection")
                .await
        });
        (
            client,
            server,
            outbound.expect("client connects"),
            inbound.expect("server accepts"),
        )
    }

    #[tokio::test]
    async fn preamble_round_trips_before_media() {
        let (mut sender, mut receiver) = duplex(1024);
        let preamble = VideoPreamble::new(
            VideoSessionId::new(),
            VideoMediaDescriptor::display(VideoCodec::H264, 1280, 720),
        );

        let send = tokio::spawn(async move { write_preamble(&mut sender, preamble).await });
        let received = read_preamble(&mut receiver).await;

        assert_eq!(received.expect("preamble is received"), preamble);
        assert!(send.await.expect("writer joins").is_ok());
    }

    #[tokio::test]
    async fn cancelled_preamble_read_returns_without_waiting_for_peer() {
        let (_sender, mut receiver) = duplex(1024);
        let cancel = tokio_util::sync::CancellationToken::new();
        cancel.cancel();

        let result = negotiate(
            Instant::now() + Duration::from_secs(1),
            &cancel,
            read_preamble(&mut receiver),
        )
        .await;

        assert_eq!(
            result.expect_err("cancelled read fails").kind(),
            std::io::ErrorKind::Interrupted
        );
    }

    #[tokio::test]
    async fn elapsed_deadline_leaves_buffered_preamble_unread() {
        let (mut sender, mut receiver) = duplex(128);
        let preamble = VideoPreamble::new(
            VideoSessionId::new(),
            VideoMediaDescriptor::display(VideoCodec::H264, 1280, 720),
        );
        write_preamble(&mut sender, preamble).await.unwrap();
        let error = negotiate(
            Instant::now(),
            &CancellationToken::new(),
            read_preamble(&mut receiver),
        )
        .await
        .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert_eq!(read_preamble(&mut receiver).await.unwrap(), preamble);
    }

    #[tokio::test]
    async fn partial_preamble_returns_unexpected_eof() {
        let (mut sender, mut receiver) = duplex(1024);
        tokio::io::AsyncWriteExt::write_all(&mut sender, &[0, 4, 1])
            .await
            .expect("prefix writes");
        drop(sender);

        let result = read_preamble(&mut receiver).await;

        assert_eq!(
            result.expect_err("partial preamble fails").kind(),
            std::io::ErrorKind::UnexpectedEof
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn real_iroh_peers_exchange_preamble_and_bounded_media_frame() {
        let (client, server, outbound, inbound) = iroh_pair().await;
        let preamble = VideoPreamble::new(
            VideoSessionId::new(),
            VideoMediaDescriptor::display(VideoCodec::H264, 1280, 720),
        );
        let payload = vec![0x5A; VIDEO_MEDIA_MAX_FRAME_LENGTH];
        let expected = payload.clone();

        let sender_connection = outbound.clone();
        let sender = tokio::spawn(async move {
            let mut stream = sender_connection
                .open_uni()
                .await
                .expect("uni stream opens");
            write_preamble(&mut stream, preamble)
                .await
                .expect("preamble writes");
            let codec = LengthDelimitedCodec::builder()
                .max_frame_length(VIDEO_MEDIA_MAX_FRAME_LENGTH)
                .new_codec();
            let mut framed = FramedWrite::new(stream, codec);
            framed
                .send(Bytes::from(payload))
                .await
                .expect("media frame writes");
            framed.into_inner().finish().expect("stream finishes");
        });
        let mut stream = inbound.accept_uni().await.expect("uni stream accepted");
        assert_eq!(
            read_preamble(&mut stream).await.expect("preamble reads"),
            preamble
        );
        let codec = LengthDelimitedCodec::builder()
            .max_frame_length(VIDEO_MEDIA_MAX_FRAME_LENGTH)
            .new_codec();
        let mut framed = FramedRead::new(stream, codec);
        assert_eq!(
            framed
                .next()
                .await
                .expect("media frame arrives")
                .expect("media frame reads")
                .as_ref(),
            expected.as_slice()
        );
        sender.await.expect("sender joins");
        client.close().await;
        server.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn receiver_reports_failed_startup_when_preamble_does_not_match() {
        let (client, server, outbound, inbound) = iroh_pair().await;
        let expected = VideoPreamble::new(
            VideoSessionId::new(),
            VideoMediaDescriptor::display(VideoCodec::H264, 1280, 720),
        );
        let mismatched = VideoPreamble::new(
            VideoSessionId::new(),
            VideoMediaDescriptor::display(VideoCodec::H264, 1280, 720),
        );
        let cancellation = CancellationToken::new();
        let (startup_sender, startup_receiver) = tokio::sync::oneshot::channel();
        let receiver = tokio::spawn(async move {
            run_receiver(
                &inbound,
                expected,
                PlaybackConfig::new(Decoder::H264, 800, 600),
                Instant::now() + Duration::from_secs(5),
                &cancellation,
                startup_sender,
            )
            .await
        });
        let mut stream = outbound.open_uni().await.expect("uni stream opens");
        write_preamble(&mut stream, mismatched)
            .await
            .expect("mismatched preamble writes");

        assert_eq!(
            startup_receiver.await.expect("startup result is reported"),
            VideoWorkerStartup::Failed
        );
        assert!(receiver.await.expect("receiver worker joins").is_err());
        client.close().await;
        server.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn receiver_fails_startup_if_peer_stalls_mid_preamble() {
        let (client, server, outbound, inbound) = iroh_pair().await;
        let expected = VideoPreamble::new(
            VideoSessionId::new(),
            VideoMediaDescriptor::display(VideoCodec::H264, 1280, 720),
        );
        let mut stream = outbound.open_uni().await.expect("uni stream opens");
        stream
            .write_all(&[0, 37, 1])
            .await
            .expect("partial preamble writes");
        let cancellation = CancellationToken::new();
        let (startup, observed) = tokio::sync::oneshot::channel();
        let worker = run_receiver(
            &inbound,
            expected,
            PlaybackConfig::new(Decoder::H264, 800, 600),
            Instant::now() + Duration::from_secs(2),
            &cancellation,
            startup,
        );
        let (result, startup) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(worker, observed)
        })
        .await
        .expect("incomplete preamble must not strand the worker");
        assert!(matches!(result.unwrap_err().kind,
            crate::internal::error::ErrorKind::Io(error) if error.kind() == std::io::ErrorKind::TimedOut));
        assert_eq!(startup.unwrap(), VideoWorkerStartup::Failed);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), stream.stopped())
                .await
                .expect("receiver stops the stream")
                .unwrap(),
            Some(iroh::endpoint::VarInt::from_u32(1))
        );
        client.close().await;
        server.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sender_fails_startup_if_peer_cannot_accept_the_whole_preamble() {
        use crate::internal::error::ErrorKind;
        use crate::internal::video::platform::{Device, Encoder};
        use crate::types::RecordingConfig;
        use iroh::endpoint::{QuicTransportConfig, VarInt};

        let transport = QuicTransportConfig::builder()
            .stream_receive_window(VarInt::from_u32(3))
            .build();
        let (client, server, outbound, inbound) = iroh_pair_with_config(transport).await;
        let preamble = VideoPreamble::new(
            VideoSessionId::new(),
            VideoMediaDescriptor::display(VideoCodec::H264, 1280, 720),
        );
        let config = RecordingConfig {
            encoder: Encoder::Libx264,
            device: Device::X11Grab,
            bitrate: 2_000_000,
            framerate: 30,
            height: Some(720),
        };
        let (startup, observed) = tokio::sync::oneshot::channel();
        let worker_connection = outbound.clone();
        let worker = tokio::spawn(async move {
            super::run_sender(
                &worker_connection,
                preamble,
                config,
                Instant::now() + Duration::from_secs(2),
                &CancellationToken::new(),
                startup,
            )
            .await
        });
        let mut stream = tokio::time::timeout(Duration::from_secs(5), inbound.accept_uni())
            .await
            .unwrap()
            .unwrap();
        let mut first_byte = [0; 1];
        stream
            .read_exact(&mut first_byte)
            .await
            .expect("sender begins writing the preamble");
        let error = tokio::time::timeout(Duration::from_secs(5), worker)
            .await
            .expect("blocked writer exits")
            .unwrap()
            .unwrap_err();
        assert!(
            matches!(error.kind, ErrorKind::Io(error) if error.kind() == std::io::ErrorKind::TimedOut)
        );
        assert_eq!(observed.await.unwrap(), VideoWorkerStartup::Failed);
        let remaining = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(64))
            .await
            .expect("sender resets the incomplete stream");
        assert!(
            matches!(remaining, Err(iroh::endpoint::ReadToEndError::Read(iroh::endpoint::ReadError::Reset(code))) if code == VarInt::from_u32(1))
        );
        client.close().await;
        server.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn real_iroh_accept_wait_is_cancelled_and_joined() {
        let (client, server, _outbound, inbound) = iroh_pair().await;
        let cancellation = CancellationToken::new();
        let expected = VideoPreamble::new(
            VideoSessionId::new(),
            VideoMediaDescriptor::display(VideoCodec::H264, 1280, 720),
        );
        let (startup, observed) = tokio::sync::oneshot::channel();
        let receiver = run_receiver(
            &inbound,
            expected,
            PlaybackConfig::new(Decoder::H264, 800, 600),
            Instant::now() + Duration::from_secs(15),
            &cancellation,
            startup,
        );
        tokio::pin!(receiver);
        assert!(futures_util::poll!(&mut receiver).is_pending());
        cancellation.cancel();
        tokio::time::timeout(Duration::from_secs(2), receiver)
            .await
            .expect("cancelled receiver exits")
            .expect("cancel is a clean shutdown");
        assert_eq!(observed.await.unwrap(), VideoWorkerStartup::Failed);
        client.close().await;
        server.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn slot_becomes_idle_only_after_real_iroh_accept_worker_joins() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let (client, server, _outbound, inbound) = iroh_pair().await;
        let (events, mut observed) = tokio::sync::mpsc::unbounded_channel();
        let slot = Arc::new(VideoSlot::new("peer".into(), events));
        let descriptor = VideoMediaDescriptor::display(VideoCodec::H264, 1280, 720);
        let session_id = VideoSessionId::new();
        let launch = slot
            .receive(VideoControl::offer(session_id, descriptor), true)
            .await
            .launch()
            .expect("accepted offer arms receiver");
        let joined = Arc::new(AtomicBool::new(false));
        let worker_joined = Arc::clone(&joined);
        let cancellation = launch.cancellation().clone();
        let worker = async move {
            tokio::select! {
                biased;
                _ = cancellation.cancelled() => {}
                _ = inbound.accept_uni() => {}
            }
            worker_joined.store(true, Ordering::Relaxed);
            VideoTerminalReason::TransportEnded
        };
        assert!(slot.install(&launch, worker).await);

        slot.cancel_and_join(launch.attempt(), VideoTerminalReason::Teardown)
            .await;

        assert!(joined.load(Ordering::Relaxed));
        assert_eq!(observed.try_recv().unwrap().phase, VideoPhase::Starting);
        let terminal = observed.try_recv().unwrap();
        assert_eq!(terminal.identity.session_id, session_id);
        assert_eq!(
            terminal.terminal_reason,
            Some(VideoTerminalReason::Teardown)
        );
        client.close().await;
        server.close().await;
    }
}
