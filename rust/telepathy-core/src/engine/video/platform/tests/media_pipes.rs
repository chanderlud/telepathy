use crate::engine::video::platform::media_pipes::{
    forward_capture_chunks, forward_playback_frames,
};
use bytes::BytesMut;
use futures_util::stream;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::time::timeout;
use tokio_util::codec::{FramedWrite, LengthDelimitedCodec};

struct PartialWriter(Vec<u8>);

impl AsyncWrite for PartialWriter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _context: &mut Context<'_>,
        source: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let written = source.len().min(2);
        self.0.extend_from_slice(&source[..written]);
        Poll::Ready(Ok(written))
    }

    fn poll_flush(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: Pin<&mut Self>,
        _context: &mut Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn playback_writes_each_frame_completely_and_stops_on_a_reset() {
    let payload = BytesMut::from(&b"complete frame payload"[..]);
    let mut frames = stream::iter([Ok::<_, std::io::Error>(payload.clone())]);
    let mut writer = PartialWriter(Vec::new());
    forward_playback_frames(&mut frames, &mut writer)
        .await
        .unwrap();
    assert_eq!(writer.0, payload);

    let mut reset = stream::iter([Err::<BytesMut, _>(std::io::Error::new(
        std::io::ErrorKind::ConnectionReset,
        "media stream reset",
    ))]);
    let mut writer = PartialWriter(Vec::new());
    assert!(
        forward_playback_frames(&mut reset, &mut writer)
            .await
            .is_err()
    );
    assert!(writer.0.is_empty());
}

#[tokio::test]
async fn closed_pipes_fail_capture_and_playback() {
    let (writer, reader) = tokio::io::duplex(128);
    drop(reader);
    let mut transport = FramedWrite::new(writer, LengthDelimitedCodec::new());
    let mut source = &b"captured video"[..];
    assert!(
        forward_capture_chunks(&mut source, &mut transport)
            .await
            .is_err()
    );

    let (mut writer, reader) = tokio::io::duplex(128);
    drop(reader);
    let mut frames = stream::iter([Ok::<_, std::io::Error>(BytesMut::from(&b"encoded"[..]))]);
    assert!(
        forward_playback_frames(&mut frames, &mut writer)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn blocked_capture_stops_promptly_when_cancelled() {
    let (mut source_writer, mut source_reader) = tokio::io::duplex(128);
    let source = tokio::spawn(async move {
        let _ = source_writer.write_all(&vec![9_u8; 64 * 1024]).await;
    });
    let (frame_writer, _held_reader) = tokio::io::duplex(128);
    let mut transport = FramedWrite::new(frame_writer, LengthDelimitedCodec::new());
    let stop = tokio_util::sync::CancellationToken::new();
    let transfer = tokio::spawn({
        let stop = stop.clone();
        async move {
            tokio::select! {
                _ = forward_capture_chunks(&mut source_reader, &mut transport) => false,
                _ = stop.cancelled() => true,
            }
        }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !transfer.is_finished(),
        "capture waits while the receiver is not reading"
    );

    stop.cancel();

    assert!(
        timeout(Duration::from_secs(1), transfer)
            .await
            .unwrap()
            .unwrap()
    );
    timeout(Duration::from_secs(1), source)
        .await
        .unwrap()
        .unwrap();
}
