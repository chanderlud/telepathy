//! The write half of a session's control stream, owned by its own task. The peer decides
//! how fast a stream takes data, so the session and its calls only queue frames.
//! Otherwise a peer that stops reading could keep a call from ending.

use crate::internal::error::ErrorKind;
use crate::internal::messages::ProtocolMessage;
use crate::internal::runtime::spawn_task;
use crate::internal::{MAX_RINGTONE_LENGTH, Result, SESSION_MAX_FRAME_LENGTH};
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

/// The framing of both directions of the control stream.
pub(crate) fn control_codec() -> LengthDelimitedCodec {
    LengthDelimitedCodec::builder()
        .max_frame_length(SESSION_MAX_FRAME_LENGTH)
        .length_field_type::<u64>()
        .new_codec()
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
mod tests {
    use super::*;
    use crate::internal::messages::AudioHeader;
    use crate::internal::video::call::tests::iroh_pair;
    use futures_util::poll;
    use std::pin::pin;
    use tokio::io::{AsyncReadExt, duplex};
    use tokio::time::{Instant, sleep};

    /// How much the stream takes before the peer reads.
    const WINDOW: usize = 1024;

    /// A writer without its task, so that a test decides how many bytes the peer has taken.
    struct Unwritten {
        writer: ControlWriter,
        taken: watch::Sender<u64>,
        queue: UnboundedReceiver<BytesMut>,
        local: Connection,
        _peers: (iroh::Endpoint, iroh::Endpoint, Connection),
    }

    impl Unwritten {
        async fn new() -> Self {
            let (client, server, remote, local) = iroh_pair().await;
            let (frames, queue) = unbounded_channel();
            let (taken, written) = watch::channel(0);
            let writer = ControlWriter {
                connection: local.clone(),
                codec: control_codec(),
                frames,
                queued: 0,
                written,
            };
            Self {
                writer,
                taken,
                queue,
                local,
                _peers: (client, server, remote),
            }
        }
    }

    fn frame(length: usize) -> BytesMut {
        BytesMut::from_iter((0..length).map(|index| index as u8))
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_peer_that_keeps_reading_gets_the_whole_frame() {
        let (mut stream, mut peer) = duplex(WINDOW);
        let (frames, mut queue) = unbounded_channel();
        let (progress, written) = watch::channel(0);
        let sent = frame(10 * WINDOW);
        frames.send(sent.clone()).unwrap();
        drop(frames);
        let started = Instant::now();

        // Owns the stream, so the peer sees it end if the writer gives up.
        let writing =
            tokio::spawn(async move { write_frames(&mut stream, &mut queue, &progress).await });
        let mut received = vec![0; sent.len()];
        for part in received.chunks_mut(WINDOW) {
            sleep(STALL_TIMEOUT - Duration::from_secs(1)).await;
            peer.read_exact(part)
                .await
                .expect("a peer that keeps reading is not stalled");
        }

        writing.await.unwrap().unwrap();
        assert_eq!(received, sent);
        assert_eq!(*written.borrow(), sent.len() as u64);
        assert!(started.elapsed() > 5 * STALL_TIMEOUT);
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_that_stops_reading_fails_the_stream() {
        let (mut stream, _peer) = duplex(WINDOW);
        let (frames, mut queue) = unbounded_channel();
        let (progress, written) = watch::channel(0);
        frames.send(frame(WINDOW + 1)).unwrap();
        let started = Instant::now();

        let error = write_frames(&mut stream, &mut queue, &progress)
            .await
            .expect_err("the last byte never fits");

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(started.elapsed(), STALL_TIMEOUT);
        assert_eq!(*written.borrow(), WINDOW as u64);
    }

    fn chat(length: usize) -> ProtocolMessage {
        ProtocolMessage::Chat {
            text: "n".repeat(length),
            attachments: vec![],
        }
    }

    fn offer(ringtone: usize) -> ProtocolMessage {
        ProtocolMessage::Hello {
            ringtone: Some(vec![0; ringtone]),
            audio_header: AudioHeader::default(),
            room_hash: None,
            offer_id: 0x3a77_c1d0_52be_9f64,
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_largest_chat_and_offer_may_wait_and_anything_past_them_ends_the_session() {
        // The remote connection stays open and never reads.
        let (_client, _server, _remote, local) = iroh_pair().await;
        let mut writer = ControlWriter::new(local.clone(), local.open_uni().await.unwrap());

        writer
            .enqueue(&chat(SESSION_MAX_FRAME_LENGTH - 64))
            .unwrap();
        writer.enqueue(&offer(MAX_RINGTONE_LENGTH)).unwrap();
        writer.enqueue(&ProtocolMessage::goodbye()).unwrap();
        assert!(local.close_reason().is_none());

        writer
            .enqueue(&offer(MAX_RINGTONE_LENGTH))
            .expect_err("a second large offer does not fit");
        assert!(local.close_reason().is_some());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_largest_chat_and_offer_and_64_kib_may_wait_and_not_a_frame_more() {
        const CHAT_FRAME_OVERHEAD: usize = 20;
        const OFFER_FRAME_OVERHEAD: usize = 40;
        const KEEP_ALIVE_FRAME: u64 = 12;
        const LIMIT: u64 = (8 + 4) * 1024 * 1024 + 64 * 1024;
        let mut stalled = Unwritten::new().await;
        let writer = &mut stalled.writer;

        writer
            .enqueue(&chat(SESSION_MAX_FRAME_LENGTH - 12))
            .unwrap();
        writer.enqueue(&offer(MAX_RINGTONE_LENGTH)).unwrap();
        let small = 64 * 1024 - (8 + OFFER_FRAME_OVERHEAD) - CHAT_FRAME_OVERHEAD;
        let limit = writer.enqueue(&chat(small)).unwrap();
        assert_eq!(limit, LIMIT);

        // The peer takes as much as the next frame adds.
        stalled.taken.send(KEEP_ALIVE_FRAME).unwrap();
        let end = writer.enqueue(&ProtocolMessage::KeepAlive).unwrap();
        assert_eq!(end, limit + KEEP_ALIVE_FRAME);
        assert!(stalled.local.close_reason().is_none());

        writer
            .enqueue(&ProtocolMessage::KeepAlive)
            .expect_err("twelve bytes past the limit");
        assert!(stalled.local.close_reason().is_some());
        let mut queued = 0;
        while let Ok(frame) = stalled.queue.try_recv() {
            queued += frame.len() as u64;
        }
        assert_eq!(queued, end, "a refused frame is not queued");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_position_is_written_once_the_peer_took_that_many_bytes() {
        let mut stalled = Unwritten::new().await;
        let first = stalled.writer.enqueue(&chat(100)).unwrap();
        let last = stalled.writer.enqueue(&ProtocolMessage::goodbye()).unwrap();
        let writer = &stalled.writer;
        let mut first_written = pin!(writer.written(first));
        let mut drained = pin!(writer.drained());
        assert!(poll!(&mut first_written).is_pending());

        stalled.taken.send(first).unwrap();
        assert!(poll!(&mut first_written).is_ready());
        assert!(poll!(&mut drained).is_pending(), "the goodbye still waits");
        stalled.taken.send(last).unwrap();
        assert!(poll!(&mut drained).is_ready());

        // A stream that failed never gets further, and nothing waits for it.
        drop(stalled.taken);
        assert!(poll!(pin!(writer.written(last + 1))).is_ready());
    }

    /// The session's reader learns of the failure from the closed connection.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_write_closes_the_connection() {
        let (_client, _server, remote, local) = iroh_pair().await;
        let mut writer = ControlWriter::new(local.clone(), local.open_uni().await.unwrap());
        writer.enqueue(&chat(SESSION_MAX_FRAME_LENGTH / 2)).unwrap();
        let mut stream = remote.accept_uni().await.unwrap();

        stream.stop(VarInt::from_u32(0)).unwrap();

        timeout(Duration::from_secs(5), local.closed())
            .await
            .expect("the writer closes the connection");
    }

    /// A replaced session leaves its connection to close with its last handle.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_dropped_writer_lets_go_of_its_connection() {
        let (_client, _server, remote, local) = iroh_pair().await;
        let stream = local.open_uni().await.unwrap();
        let mut writer = ControlWriter::new(local, stream);
        writer.enqueue(&chat(SESSION_MAX_FRAME_LENGTH / 2)).unwrap();
        // Unread, so the task is in the middle of the frame.
        let _unread = remote.accept_uni().await.unwrap();

        drop(writer);

        timeout(Duration::from_secs(5), remote.closed())
            .await
            .expect("nothing else holds the connection");
    }

    /// The peer does not read, so the frame behind the stream's window never arrives.
    #[tokio::test(flavor = "multi_thread")]
    async fn finishing_gives_up_on_a_peer_that_does_not_read() {
        let (_client, _server, remote, local) = iroh_pair().await;
        let stream = local.open_uni().await.unwrap();
        let mut writer = ControlWriter::new(local, stream);
        writer.enqueue(&chat(SESSION_MAX_FRAME_LENGTH / 2)).unwrap();
        let _unread = remote.accept_uni().await.unwrap();
        let started = Instant::now();

        timeout(5 * FINISH_TIMEOUT, writer.finish())
            .await
            .expect("the wait for the peer is bounded");

        assert!(
            started.elapsed() >= FINISH_TIMEOUT,
            "{:?}",
            started.elapsed()
        );
    }
}
