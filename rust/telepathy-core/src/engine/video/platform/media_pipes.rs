//! Moves media between the pipes of the video processes and the transport.

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use std::fmt::Display;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const BUFFER_SIZE: usize = 512;

pub(super) async fn forward_capture_chunk<R, S>(
    stdout: &mut R,
    transport: &mut S,
) -> std::io::Result<bool>
where
    R: AsyncRead + Unpin,
    S: futures_util::Sink<Bytes> + Unpin,
    S::Error: Display,
{
    let mut frame = [0_u8; BUFFER_SIZE];
    let read = stdout.read(&mut frame).await?;
    if read == 0 {
        return Ok(false);
    }
    transport
        .send(Bytes::copy_from_slice(&frame[..read]))
        .await
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    Ok(true)
}

pub(super) async fn forward_capture_chunks<R, S>(
    stdout: &mut R,
    transport: &mut S,
) -> std::io::Result<()>
where
    R: AsyncRead + Unpin,
    S: futures_util::Sink<Bytes> + Unpin,
    S::Error: Display,
{
    while forward_capture_chunk(stdout, transport).await? {}
    Ok(())
}

pub(super) async fn forward_playback_frame<S, W, E>(
    transport: &mut S,
    stdin: &mut W,
) -> std::io::Result<bool>
where
    S: futures_util::Stream<Item = std::result::Result<bytes::BytesMut, E>> + Unpin,
    W: AsyncWrite + Unpin,
    E: Display,
{
    while let Some(message) = transport.next().await {
        let message = message.map_err(|error| std::io::Error::other(error.to_string()))?;
        if !message.is_empty() {
            stdin.write_all(&message).await?;
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) async fn forward_playback_frames<S, W, E>(
    transport: &mut S,
    stdin: &mut W,
) -> std::io::Result<()>
where
    S: futures_util::Stream<Item = std::result::Result<bytes::BytesMut, E>> + Unpin,
    W: AsyncWrite + Unpin,
    E: Display,
{
    while forward_playback_frame(transport, stdin).await? {}
    Ok(())
}
