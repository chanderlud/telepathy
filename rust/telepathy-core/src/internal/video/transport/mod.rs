use crate::internal::error::{Error as CoreError, ErrorKind as CoreErrorKind};
use crate::internal::video::platform;
use crate::internal::video::{
    VIDEO_MEDIA_MAX_FRAME_LENGTH, VIDEO_NEGOTIATION_TIMEOUT, VIDEO_PREAMBLE_MAX_LENGTH,
    VideoPreamble, VideoProtocolError, VideoSessionId, VideoWorkerStartup, decode_preamble,
    encode_preamble,
};
use crate::types::RecordingConfig;
use futures_util::future::BoxFuture;
use futures_util::stream::FuturesUnordered;
use futures_util::{FutureExt, StreamExt};
use iroh::endpoint::{Connection, RecvStream, SendStream, VarInt};
use std::collections::HashMap;
use std::future::Future;
use std::io::{Error, ErrorKind, Result};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::oneshot;
#[cfg(not(target_family = "wasm"))]
use tokio::time::sleep;
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};
use tokio_util::sync::CancellationToken;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::sleep;

/// Application codes for ending a media stream early.
///
/// A receiver that finishes normally (for example, the user closed the playback window) stops
/// the stream with CLOSED, which the sender treats as a clean end of the session.
pub(crate) const VIDEO_STREAM_CLOSED: VarInt = VarInt::from_u32(0);
pub(crate) const VIDEO_STREAM_FAILED: VarInt = VarInt::from_u32(1);
/// The stream names no session that is waiting for media.
pub(crate) const VIDEO_STREAM_REFUSED: VarInt = VarInt::from_u32(2);
/// Bounds how many unidentified streams a peer can make this side read at once.
const MAX_PENDING_PREAMBLES: usize = 4;

/// A media stream whose preamble has been read and matched to a session.
pub(crate) type InboundStream = (VideoPreamble, RecvStream);

fn protocol_error(error: VideoProtocolError) -> Error {
    Error::new(
        ErrorKind::InvalidData,
        format!("invalid video transport data: {error:?}"),
    )
}

pub(crate) async fn write_preamble<W>(writer: &mut W, preamble: VideoPreamble) -> Result<()>
where
    W: AsyncWrite + Unpin,
{
    let bytes = encode_preamble(&preamble).map_err(protocol_error)?;
    let length = u16::try_from(bytes.len())
        .map_err(|_| Error::new(ErrorKind::InvalidInput, "video preamble exceeds u16 length"))?;
    writer.write_u16(length).await?;
    writer.write_all(&bytes).await
}

pub(crate) async fn read_preamble<R>(reader: &mut R) -> Result<VideoPreamble>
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

async fn cancellable<T, E: Into<Error>>(
    cancellation: &CancellationToken,
    operation: impl Future<Output = std::result::Result<T, E>>,
) -> Result<T> {
    tokio::select! {
        biased;
        _ = cancellation.cancelled() => Err(Error::new(ErrorKind::Interrupted, "video transport cancelled")),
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

fn media_codec() -> LengthDelimitedCodec {
    LengthDelimitedCodec::builder()
        .max_frame_length(VIDEO_MEDIA_MAX_FRAME_LENGTH)
        .new_codec()
}

/// Opens the media stream for a sending session and runs the platform capture into it.
///
/// The caller's deadline bounds startup by cancelling this worker.
pub(crate) async fn run_sender(
    connection: &Connection,
    preamble: VideoPreamble,
    config: RecordingConfig,
    cancellation: &CancellationToken,
    startup: oneshot::Sender<VideoWorkerStartup>,
) -> std::result::Result<(), CoreError> {
    let mut stream = match cancellable(cancellation, connection.open_uni()).await {
        Ok(stream) => stream,
        Err(error) => return failed_startup(startup, error, cancellation),
    };
    if let Err(error) = cancellable(cancellation, write_preamble(&mut stream, preamble)).await {
        let _ = stream.reset(VIDEO_STREAM_FAILED);
        return failed_startup(startup, error, cancellation);
    }
    let mut framed = FramedWrite::new(stream, media_codec());
    let result = platform::run_sender(&mut framed, cancellation, config, startup).await;
    close_sender(framed.into_inner(), result, cancellation)
}

/// Finishes or resets a sender's stream, treating a receiver's clean close as a clean end.
pub(crate) fn close_sender(
    mut stream: SendStream,
    result: std::result::Result<(), CoreError>,
    cancellation: &CancellationToken,
) -> std::result::Result<(), CoreError> {
    let closed_by_receiver = matches!(
        stream.stopped().now_or_never(),
        Some(Ok(Some(code))) if code == VIDEO_STREAM_CLOSED
    );
    if result.is_ok() || cancellation.is_cancelled() {
        let _ = stream.finish();
        return result;
    }
    if closed_by_receiver {
        return Ok(());
    }
    let _ = stream.reset(VIDEO_STREAM_FAILED);
    result
}

/// Waits for this session's routed media stream and plays it back.
pub(crate) async fn run_receiver(
    stream: oneshot::Receiver<InboundStream>,
    expected: VideoPreamble,
    playback: platform::PlaybackConfig,
    cancellation: &CancellationToken,
    startup: oneshot::Sender<VideoWorkerStartup>,
) -> std::result::Result<(), CoreError> {
    let routed = tokio::select! {
        biased;
        _ = cancellation.cancelled() => None,
        routed = stream => routed.ok(),
    };
    let Some((preamble, mut stream)) = routed else {
        // The router closes only when its call ends. Teardown or the session deadline cancels
        // this worker, so the session ends with that reason rather than a spurious failure.
        cancellation.cancelled().await;
        let _ = startup.send(VideoWorkerStartup::Failed);
        return Ok(());
    };
    if preamble != expected {
        let _ = stream.stop(VIDEO_STREAM_FAILED);
        let _ = startup.send(VideoWorkerStartup::Failed);
        return Err(CoreErrorKind::TransportRecv.into());
    }
    let mut framed = FramedRead::new(stream, media_codec());
    let result = platform::run_receiver(&mut framed, cancellation, playback, startup).await;
    let mut stream = framed.into_inner();
    let code = if result.is_ok() {
        VIDEO_STREAM_CLOSED
    } else {
        VIDEO_STREAM_FAILED
    };
    let _ = stream.stop(code);
    result
}

/// Routes incoming media streams to receiving sessions by the session id in their preamble.
///
/// One router serves the whole call, so a late stream from an earlier session can never be
/// mistaken for the stream a newer session is waiting for.
pub(crate) struct InboundStreams {
    waiting: HashMap<VideoSessionId, oneshot::Sender<InboundStream>>,
    reading: FuturesUnordered<BoxFuture<'static, Option<InboundStream>>>,
}

impl InboundStreams {
    pub(crate) fn new() -> Self {
        Self {
            waiting: HashMap::new(),
            reading: FuturesUnordered::new(),
        }
    }

    /// Registers a receiving session before Ready is sent, so its stream always has a home.
    pub(crate) fn expect(
        &mut self,
        session_id: VideoSessionId,
    ) -> oneshot::Receiver<InboundStream> {
        self.waiting.retain(|_, waiting| !waiting.is_closed());
        let (sender, receiver) = oneshot::channel();
        self.waiting.insert(session_id, sender);
        receiver
    }

    pub(crate) fn can_read_more(&self) -> bool {
        self.reading.len() < MAX_PENDING_PREAMBLES
    }

    pub(crate) fn is_reading(&self) -> bool {
        !self.reading.is_empty()
    }

    /// Starts reading the preamble of a newly accepted stream.
    pub(crate) fn read(&mut self, mut stream: RecvStream) {
        self.reading.push(Box::pin(async move {
            let preamble = tokio::select! {
                result = read_preamble(&mut stream) => result.ok(),
                _ = sleep(VIDEO_NEGOTIATION_TIMEOUT) => None,
            };
            match preamble {
                Some(preamble) => Some((preamble, stream)),
                None => {
                    let _ = stream.stop(VIDEO_STREAM_REFUSED);
                    None
                }
            }
        }));
    }

    /// Resolves the next stream whose preamble was read. Unreadable streams are refused.
    pub(crate) async fn next_identified(&mut self) -> Option<InboundStream> {
        loop {
            match self.reading.next().await {
                Some(Some(identified)) => return Some(identified),
                Some(None) => {}
                None => return None,
            }
        }
    }

    /// Hands a stream to the session it names, or refuses it if no session is waiting.
    pub(crate) fn route(&mut self, (preamble, mut stream): InboundStream) {
        let Some(waiting) = self.waiting.remove(&preamble.session_id()) else {
            let _ = stream.stop(VIDEO_STREAM_REFUSED);
            return;
        };
        if let Err((_, mut stream)) = waiting.send((preamble, stream)) {
            let _ = stream.stop(VIDEO_STREAM_REFUSED);
        }
    }
}

#[cfg(test)]
mod tests;
