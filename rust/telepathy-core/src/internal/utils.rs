use crate::internal::callbacks::CoreStatisticsCallback;
use crate::internal::error::{AudioStreamError, Error, ErrorKind};
use crate::internal::messages::ProtocolMessage;
use crate::internal::state::StatisticsCollectorState;
use crate::internal::video::{VideoControl, VideoRejectReason};
use crate::overlay::{CONNECTED, LATENCY, LOSS};
use crate::types::Statistics;
use bytes::{Bytes, BytesMut};
#[cfg(feature = "flutter")]
pub use flutter_rust_bridge::JoinHandle;
use futures_util::{SinkExt, StreamExt};
use iroh::endpoint::{RecvStream, SendStream};
use kanal::AsyncReceiver;
use speedy::{Readable, Writable};
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;
use telepathy_audio::internal::buffer_pool::PooledBuffer;
use telepathy_audio::io::traits::ClosedOrFailed;
use telepathy_audio::io::{AudioDataSink, AudioDataSource};
use tokio::select;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, error::TryRecvError};
#[cfg(all(feature = "native", not(feature = "flutter")))]
pub use tokio::task::JoinHandle;
#[cfg(not(target_family = "wasm"))]
use tokio::time::interval;
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};
use tokio_util::sync::CancellationToken;
use tracing::debug;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::interval;

type Result<T> = std::result::Result<T, Error>;

/// An `AudioDataSink` backed by a `kanal` channel.
pub(crate) struct KanalSink {
    sender: kanal::Sender<PooledBuffer>,
}

impl KanalSink {
    pub fn new(sender: kanal::AsyncSender<PooledBuffer>) -> Self {
        Self {
            sender: sender.to_sync(),
        }
    }
}

impl AudioDataSink for KanalSink {
    fn send(&self, data: PooledBuffer) -> std::result::Result<(), ClosedOrFailed> {
        self.sender.send(data).map_err(|_| ClosedOrFailed::Closed)
    }
}

/// An `AudioDataSource` backed by a `kanal` channel.
pub(crate) struct KanalSource {
    receiver: kanal::Receiver<Bytes>,
}

impl KanalSource {
    pub(crate) fn new(receiver: kanal::Receiver<Bytes>) -> Self {
        Self { receiver }
    }
}

impl AudioDataSource for KanalSource {
    fn recv(&self) -> std::result::Result<Bytes, ClosedOrFailed> {
        self.receiver.recv().map_err(|_| ClosedOrFailed::Closed)
    }

    fn try_recv(&self) -> std::result::Result<Option<Bytes>, ClosedOrFailed> {
        self.receiver.try_recv().map_err(|_| ClosedOrFailed::Closed)
    }
}

/// Returns the percentage of the max input volume in the window compared to the max volume
pub(crate) fn level_from_window(local_max: f32, max: &mut f32) -> f32 {
    *max = max.max(local_max);
    if *max != 0_f32 {
        let level = local_max / *max;
        if level < 0.01 { 0_f32 } else { level }
    } else {
        0_f32
    }
}

/// Writes a message to the stream
pub(crate) async fn write_message(
    transport: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
    message: &ProtocolMessage,
) -> Result<()> {
    if let ProtocolMessage::Video { control } = message {
        control
            .validate()
            .map_err(|_| speedy::Error::custom("invalid outgoing video control"))?;
    }
    let buffer = message.write_to_vec()?;
    transport
        .send(Bytes::from(buffer))
        .await
        .map_err(|_| ErrorKind::TransportSend.into())
}

pub(crate) enum CallMessage {
    Message(ProtocolMessage),
    RejectVideo(VideoControl),
    IgnoreVideo,
}

/// Keep a decodable but invalid video control scoped to its own attempt.
pub(crate) async fn read_call_message(
    transport: &mut FramedRead<RecvStream, LengthDelimitedCodec>,
) -> Result<CallMessage> {
    let buffer = read_frame(transport).await?;
    let (message, consumed) = ProtocolMessage::read_with_length_from_buffer(&buffer);
    let message = message?;
    if let ProtocolMessage::Video { control } = message
        && (consumed != buffer.len() || control.validate().is_err())
    {
        return Ok(match control {
            VideoControl::Offer(_) => CallMessage::RejectVideo(VideoControl::reject(
                control.session_id(),
                VideoRejectReason::InvalidDescriptor,
            )),
            _ => CallMessage::IgnoreVideo,
        });
    }
    Ok(CallMessage::Message(message))
}

pub(crate) async fn read_message(
    transport: &mut FramedRead<RecvStream, LengthDelimitedCodec>,
) -> Result<ProtocolMessage> {
    let buffer = read_frame(transport).await?;
    Ok(ProtocolMessage::read_from_buffer(&buffer)?)
}

async fn read_frame(
    transport: &mut FramedRead<RecvStream, LengthDelimitedCodec>,
) -> Result<BytesMut> {
    match transport.next().await {
        Some(Ok(frame)) => Ok(frame),
        _ => Err(ErrorKind::TransportRecv.into()),
    }
}

/// Collects statistics from throughout the application, processes them, and provides them to the frontend
pub(crate) async fn statistics_collector<C: CoreStatisticsCallback>(
    state: StatisticsCollectorState,
    callback: C,
    cancel: CancellationToken,
    efficient: bool,
    statistics_paused: Arc<AtomicBool>,
) {
    // the interval for statistics updates
    let mut update_interval = interval(Duration::from_millis(if efficient { 500 } else { 100 }));
    // the interval for the input_max and output_max to decrease
    let mut reset_interval = interval(Duration::from_secs(5));
    // max input RMS
    let mut input_max = 0_f32;
    // max output RMS
    let mut output_max = 0_f32;

    loop {
        select! {
            _ = cancel.cancelled() => {
                break;
            }
            _ = update_interval.tick() => {
                let latency = state.latency.load(Relaxed);
                let loss = state.loss.swap(0, Relaxed);
                // update overlay statistics
                LATENCY.store(latency, Relaxed);
                LOSS.store(loss, Relaxed);
                // only post statistics if not paused
                if !statistics_paused.load(Relaxed) {
                    callback.post(Statistics {
                        input_level: level_from_window(state.input_rms.swap(0_f32, Relaxed), &mut input_max),
                        output_level: level_from_window(state.output_rms.swap(0_f32, Relaxed), &mut output_max),
                        latency,
                        upload_bandwidth: state.upload_bandwidth.load(Relaxed),
                        download_bandwidth: state.download_bandwidth.load(Relaxed),
                        loss,
                    }).await;
                }
            }
            _ = reset_interval.tick() => {
                input_max /= 2_f32;
                output_max /= 2_f32;
            }
        }
    }

    // zero out the statistics when the collector ends
    callback.post(Statistics::default()).await;
    LATENCY.store(0, Relaxed);
    LOSS.store(0, Relaxed);
    CONNECTED.store(false, Relaxed);
    debug!("statistics collector returning");
}

/// Used for audio tests, plays the input into the output
pub(crate) async fn loopback(
    input_receiver: AsyncReceiver<PooledBuffer>,
    output_sender: kanal::Sender<Bytes>,
    cancel: &CancellationToken,
    end_call: &Arc<Notify>,
    stream_errors: &mut UnboundedReceiver<AudioStreamError>,
) -> Result<()> {
    let mut stream_errors_open = true;

    loop {
        select! {
            biased;

            error = stream_errors.recv(), if stream_errors_open => {
                if let Some(error) = error {
                    return Err(error.into_error_kind().into());
                }
                stream_errors_open = false;
            }
            _ = end_call.notified() => {
                break;
            }
            _ = cancel.cancelled() => {
                break;
            },
            message = input_receiver.recv() => {
                if let Ok(message) = message {
                    if output_sender.try_send(message.clone_inner().freeze()).is_err() {
                        break;
                    }
                } else {
                    break;
                }
            },
        }
    }

    match stream_errors.try_recv() {
        Ok(error) => Err(error.into_error_kind().into()),
        Err(TryRecvError::Empty | TryRecvError::Disconnected) => Ok(()),
    }
}

pub(crate) fn spawn_task<F, T>(future: F) -> JoinHandle<T>
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    #[cfg(feature = "flutter")]
    {
        flutter_rust_bridge::spawn(future)
    }

    #[cfg(all(feature = "native", not(feature = "flutter")))]
    {
        tokio::spawn(future)
    }
}

#[cfg(test)]
mod tests {
    use super::{CallMessage, read_call_message, read_message};
    use crate::internal::messages::ProtocolMessage;
    use crate::internal::video::{
        VideoCodec, VideoControl, VideoMediaDescriptor, VideoRejectReason, VideoSessionId,
    };
    use crate::internal::{ALPN, SESSION_MAX_FRAME_LENGTH};
    use bytes::Bytes;
    use futures_util::SinkExt;
    use iroh::endpoint::{Connection, presets};
    use speedy::Writable;
    use tokio_util::codec::LengthDelimitedCodec;

    async fn iroh_pair() -> (iroh::Endpoint, iroh::Endpoint, Connection, Connection) {
        let server = iroh::Endpoint::builder(presets::N0)
            .relay_mode(iroh::RelayMode::Disabled)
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

    #[tokio::test(flavor = "multi_thread")]
    async fn invalid_local_offer_writes_no_bytes_before_next_call_message() {
        let (client, server, outbound, inbound) = iroh_pair().await;
        let mut send = LengthDelimitedCodec::builder()
            .length_field_type::<u64>()
            .new_write(outbound.open_uni().await.unwrap());
        let invalid = ProtocolMessage::Video {
            control: VideoControl::offer(
                VideoSessionId::new(),
                VideoMediaDescriptor::display(VideoCodec::H264, 0, 720),
            ),
        };
        assert!(super::write_message(&mut send, &invalid).await.is_err());
        super::write_message(&mut send, &ProtocolMessage::KeepAlive)
            .await
            .unwrap();
        let mut recv = LengthDelimitedCodec::builder()
            .length_field_type::<u64>()
            .new_read(inbound.accept_uni().await.unwrap());
        assert!(matches!(
            read_message(&mut recv).await.unwrap(),
            ProtocolMessage::KeepAlive
        ));
        client.close().await;
        server.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn invalid_video_controls_leave_the_call_stream_usable() {
        let (client, server, outbound, inbound) = iroh_pair().await;
        let codec = LengthDelimitedCodec::builder()
            .max_frame_length(SESSION_MAX_FRAME_LENGTH)
            .length_field_type::<u64>()
            .new_codec();
        let mut send =
            tokio_util::codec::FramedWrite::new(outbound.open_uni().await.unwrap(), codec.clone());
        let session_id = VideoSessionId::new();
        let valid = VideoControl::offer(
            session_id,
            VideoMediaDescriptor::display(VideoCodec::H264, 1280, 720),
        );
        let invalid = VideoControl::offer(
            session_id,
            VideoMediaDescriptor::display(VideoCodec::H264, 0, 720),
        );
        let encode = |control| ProtocolMessage::Video { control }.write_to_vec().unwrap();
        let mut future_revision = encode(valid);
        let VideoControl::Offer(offer) = valid else {
            unreachable!()
        };
        // The revision is the first field in the wire offer.
        let revision = future_revision.len() - offer.write_to_vec().unwrap().len();
        future_revision[revision] = u8::MAX;
        let mut padded = encode(valid);
        padded.push(0);

        for frame in [encode(invalid), future_revision, padded] {
            send.send(Bytes::from(frame)).await.unwrap();
        }
        let mut recv =
            tokio_util::codec::FramedRead::new(inbound.accept_uni().await.unwrap(), codec);
        for _ in 0..3 {
            assert!(matches!(
                read_call_message(&mut recv).await.unwrap(),
                CallMessage::RejectVideo(reply)
                    if reply == VideoControl::reject(session_id, VideoRejectReason::InvalidDescriptor)
            ));
        }
        let invalid_ready = VideoControl::Ready {
            revision: u8::MAX,
            session_id,
        };
        send.send(Bytes::from(encode(invalid_ready))).await.unwrap();
        assert!(matches!(
            read_call_message(&mut recv).await.unwrap(),
            CallMessage::IgnoreVideo
        ));
        super::write_message(&mut send, &ProtocolMessage::Video { control: valid })
            .await
            .unwrap();
        assert!(matches!(read_call_message(&mut recv).await.unwrap(),
            CallMessage::Message(ProtocolMessage::Video { control }) if control == valid));

        let text = "Concert à Montréal 🎵".repeat(8192);
        let chat = ProtocolMessage::Chat {
            text: text.clone(),
            attachments: vec![],
        };
        super::write_message(&mut send, &chat).await.unwrap();
        assert!(matches!(read_call_message(&mut recv).await.unwrap(),
            CallMessage::Message(ProtocolMessage::Chat { text: received, .. }) if received == text));
        // Session and room readers do not negotiate video. They can ignore this
        // message like any other out-of-context offer and keep their audio stream.
        send.send(Bytes::from(encode(invalid))).await.unwrap();
        assert!(matches!(read_message(&mut recv).await.unwrap(),
            ProtocolMessage::Video { control } if control == invalid));
        send.send(Bytes::from_static(&[0xff])).await.unwrap();
        assert!(read_call_message(&mut recv).await.is_err());
        client.close().await;
        server.close().await;
    }
}

#[cfg(target_os = "ios")]
pub(crate) fn configure_audio_session() {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    use objc2_foundation::ns_string;

    unsafe {
        let av_audio_session: *mut AnyObject = msg_send![class!(AVAudioSession), sharedInstance];

        // set category to `AVAudioSessionCategoryPlayAndRecord`
        let category = ns_string!("AVAudioSessionCategoryPlayAndRecord");
        let mode = ns_string!("AVAudioSessionModeDefault");
        let error: *mut AnyObject = std::ptr::null_mut();

        let success: Bool = msg_send![av_audio_session, setCategory: category,
            mode: mode,
            options: 0_u64,
            error: &error];

        if success == Bool::NO {
            tracing::error!("Failed to set AVAudioSession category.");
        }

        let override_output: *mut AnyObject = msg_send![class!(AVAudioSession), sharedInstance];
        let _: Bool = msg_send![override_output, overrideOutputAudioPort: 1_u64, error: &error];

        // Activate the audio session
        let success: Bool = msg_send![av_audio_session, setActive: Bool::YES, error: &error];

        if success == Bool::NO {
            tracing::error!("Failed to activate AVAudioSession.");
        }
    }
}

#[cfg(target_os = "ios")]
pub(crate) fn deactivate_audio_session() {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};

    unsafe {
        let av_audio_session: *mut AnyObject = msg_send![class!(AVAudioSession), sharedInstance];

        let error: *mut AnyObject = std::ptr::null_mut();
        let success: Bool = msg_send![av_audio_session, setActive: Bool::NO, error: &error];

        if success == Bool::NO {
            tracing::error!("Failed to deactivate AVAudioSession.");
        }
    }
}
