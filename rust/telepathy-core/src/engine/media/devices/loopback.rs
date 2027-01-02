use super::{InputRoute, OutputRoute, Playback, play};
use crate::engine::Result;
use crate::engine::error::AudioStreamError;
use std::sync::Arc;
use tokio::select;
use tokio::sync::Notify;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_util::sync::CancellationToken;

/// Used for audio tests, plays the input into the output
pub(crate) async fn loopback(
    mut input_receiver: InputRoute,
    output_sender: OutputRoute,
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
                    if error.is_retired() { continue; }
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
                if let Some(message) = message {
                    if matches!(play(&output_sender, message), Playback::Closed) {
                        break;
                    }
                } else {
                    break;
                }
            },
        }
    }

    while let Ok(error) = stream_errors.try_recv() {
        if !error.is_retired() {
            return Err(error.into_error_kind().into());
        }
    }
    Ok(())
}
