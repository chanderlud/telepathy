use crate::internal::error::{AudioStreamError, Error, ErrorKind};
use crate::internal::messages::ProtocolMessage;
use bytes::Bytes;
#[cfg(feature = "flutter")]
pub use flutter_rust_bridge::JoinHandle;
use futures_util::{SinkExt, StreamExt};
use iroh::endpoint::{RecvStream, SendStream};
use kanal::AsyncReceiver;
use speedy::{Readable, Writable};
use std::future::Future;
use std::sync::Arc;
use telepathy_audio::internal::buffer_pool::PooledBuffer;
use telepathy_audio::io::traits::ClosedOrFailed;
use telepathy_audio::io::{AudioDataSink, AudioDataSource};
use tokio::select;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, error::TryRecvError};
#[cfg(all(feature = "native", not(feature = "flutter")))]
pub use tokio::task::JoinHandle;
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};
use tokio_util::sync::CancellationToken;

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

/// Writes a message to the stream
pub(crate) async fn write_message(
    transport: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
    message: &ProtocolMessage,
) -> Result<()> {
    let buffer = message.write_to_vec()?;
    transport
        .send(Bytes::from(buffer))
        .await
        .map_err(|_| ErrorKind::TransportSend.into())
}

/// Reads a message from the stream
pub(crate) async fn read_message(
    transport: &mut FramedRead<RecvStream, LengthDelimitedCodec>,
) -> Result<ProtocolMessage> {
    if let Some(Ok(buffer)) = transport.next().await {
        let message = ProtocolMessage::read_from_buffer(&buffer[..])?;
        Ok(message)
    } else {
        Err(ErrorKind::TransportRecv.into())
    }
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
