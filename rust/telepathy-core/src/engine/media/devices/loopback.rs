use crate::engine::Result;
use crate::engine::error::AudioStreamError;
use bytes::Bytes;
use kanal::AsyncReceiver;
use std::sync::Arc;
use tokio::select;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, error::TryRecvError};
use tokio_util::sync::CancellationToken;

/// Used for audio tests, plays the input into the output
pub(crate) async fn loopback(
    input_receiver: AsyncReceiver<Bytes>,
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
                    if output_sender.try_send(message).is_err() {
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
