//! The write half of a session's control stream, owned by its own task. The peer decides
//! how fast a stream takes data, so the session and its calls only queue frames.
//! Otherwise a peer that stops reading could keep a call from ending.

use super::control_codec;
use crate::engine::error::ErrorKind;
use crate::engine::runtime::spawn_task;
use crate::engine::session::messages::ProtocolMessage;
use crate::engine::{MAX_RINGTONE_LENGTH, Result, SESSION_MAX_FRAME_LENGTH};
use bytes::{Bytes, BytesMut};
use iroh::endpoint::{Connection, SendStream, VarInt};
use speedy::Writable;
use std::io;
use std::time::Duration;
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;
#[cfg(not(target_family = "wasm"))]
use tokio::time::timeout;
use tokio_util::codec::{Encoder, LengthDelimitedCodec};
use tracing::{info, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::timeout;

/// Bytes that may wait for the peer: the largest chat, the largest offer behind it, and
/// room for the small messages around them. Only a peer that keeps asking for replies
/// without reading them gets past this.
const MAX_WAITING_BYTES: usize = SESSION_MAX_FRAME_LENGTH + MAX_RINGTONE_LENGTH + 64 * 1024;

/// How long the peer may take no data at all while some is waiting. A large frame on a
/// slow link takes longer than this in total, and that is fine.
const STALL_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a session that ends waits for the peer to receive its last messages.
const FINISH_TIMEOUT: Duration = Duration::from_secs(1);

/// Queues messages for the task that writes them. A write that fails or stalls closes
/// the connection, so whoever reads from the session finds out. Dropping the writer
/// stops the task and discards what it has not written.
pub(crate) struct ControlWriter {
    connection: Connection,
    codec: LengthDelimitedCodec,
    frames: UnboundedSender<BytesMut>,
    /// Bytes ever queued. The stream position where the last queued frame ends.
    queued: u64,
    /// Bytes ever written. The task holds the sending half until it ends.
    written: watch::Receiver<u64>,
}

impl ControlWriter {
    pub(crate) fn new(connection: Connection, mut stream: SendStream) -> Self {
        let (frames, mut queue) = unbounded_channel();
        let (progress, written) = watch::channel(0);
        let task_connection = connection.clone();
        spawn_task(async move {
            let write = async {
                match write_frames(&mut stream, &mut queue, &progress).await {
                    // The session is finishing. Wait until the peer has everything.
                    Ok(()) => {
                        if stream.finish().is_ok() {
                            _ = stream.stopped().await;
                        }
                    }
                    Err(error) => {
                        info!(event = "control_write_failed", peer.id = %task_connection.remote_id(), %error);
                        task_connection.close(VarInt::from_u32(0), b"control stream failed");
                    }
                }
            };
            select! {
                _ = progress.closed() => {}
                _ = write => {}
            }
        });
        Self {
            connection,
            codec: control_codec(),
            frames,
            queued: 0,
            written,
        }
    }

    /// Queues `message` and returns the stream position where it ends, for
    /// [`Self::written`].
    pub(crate) fn enqueue(&mut self, message: &ProtocolMessage) -> Result<u64> {
        // The task may not have noticed yet that the connection is gone.
        if self.connection.close_reason().is_some() {
            return Err(ErrorKind::TransportSend.into());
        }
        let mut frame = BytesMut::new();
        self.codec
            .encode(Bytes::from(message.write_to_vec()?), &mut frame)
            .map_err(|_| ErrorKind::TransportSend)?;
        let queued = self.queued + frame.len() as u64;
        if queued - *self.written.borrow() > MAX_WAITING_BYTES as u64 {
            warn!(event = "control_queue_full", peer.id = %self.connection.remote_id());
            self.connection
                .close(VarInt::from_u32(0), b"control stream not read");
            return Err(ErrorKind::TransportSend.into());
        }
        self.frames
            .send(frame)
            .map_err(|_| ErrorKind::TransportSend)?;
        self.queued = queued;
        Ok(queued)
    }

    /// Resolves once the stream is written up to `position`, or has failed.
    pub(crate) async fn written(&self, position: u64) {
        _ = self
            .written
            .clone()
            .wait_for(|written| *written >= position)
            .await;
    }

    /// Resolves once nothing waits to be written, or the stream has failed.
    pub(crate) async fn drained(&self) {
        self.written(self.queued).await;
    }

    /// Writes what is queued and waits, bounded, for the peer to receive it. Closing a
    /// connection discards whatever has not arrived.
    pub(crate) async fn finish(self) {
        let Self {
            frames,
            mut written,
            ..
        } = self;
        drop(frames);
        _ = timeout(FINISH_TIMEOUT, async {
            while written.changed().await.is_ok() {}
        })
        .await;
    }
}

/// Writes queued frames until the queue closes, reporting every byte the stream takes.
async fn write_frames(
    stream: &mut (impl AsyncWrite + Unpin),
    queue: &mut UnboundedReceiver<BytesMut>,
    written: &watch::Sender<u64>,
) -> io::Result<()> {
    while let Some(mut frame) = queue.recv().await {
        while !frame.is_empty() {
            let count = timeout(STALL_TIMEOUT, stream.write_buf(&mut frame))
                .await
                .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
            if count == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            written.send_modify(|written| *written += count as u64);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
