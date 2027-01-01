use super::jitter_buffer::AudioJitterBuffer;
use super::packet::{HEADER_SIZE, KEEP_ALIVE_PACKET_SIZE, KEEP_ALIVE_TAG};
use crate::engine::error::Error;
use crate::engine::media::devices::OutputRoute;
use iroh::endpoint::Connection;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use telepathy_audio::FRAME_SIZE;
use tokio::select;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, timeout};
use tokio_util::bytes::Buf;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::{std::Instant, tokio::timeout};

pub(crate) async fn audio_output(
    sender: OutputRoute,
    connection: Connection,
    cancel: CancellationToken,
    loss: Arc<AtomicUsize>,
    sample_rate: u32,
) -> Result<(), Error> {
    let mut jitter = AudioJitterBuffer::new(sample_rate);
    let mut short_datagrams = 0_u64;

    let result = 'outer: loop {
        // First, emit everything whose playout deadline has arrived.
        while let Some(payload) = jitter.pop_due(Instant::now()) {
            match payload {
                Some(payload) => {
                    match sender.borrow().try_send(payload) {
                        Ok(true) => {}
                        // The output processor stalled for so long that its queue is full.
                        Ok(false) => {
                            loss.fetch_add(FRAME_SIZE, Relaxed);
                        }
                        Err(_) => {
                            info!("audio_output ended with closed channel");
                            break 'outer Ok(());
                        }
                    }
                }
                None => {
                    // We know a packet was missing because a later packet was buffered.
                    loss.fetch_add(FRAME_SIZE, Relaxed);
                }
            }
        }

        let maybe_message = if let Some(deadline) = jitter.next_deadline() {
            let wait = deadline.saturating_duration_since(Instant::now());

            select! {
                _ = cancel.cancelled() => {
                    debug!("audio_output ended with cancellation");
                    break Ok(());
                },
                result = timeout(wait, connection.read_datagram()) => {
                    result.ok()
                }
            }
        } else {
            select! {
                _ = cancel.cancelled() => {
                    debug!("audio_output ended with cancellation");
                    break Ok(());
                },
                message = connection.read_datagram() => Some(message),
            }
        };

        let Some(message) = maybe_message else {
            continue;
        };

        match message {
            Ok(mut message) => {
                let len = message.len();

                // Real audio packets always exceed the size KEEP_ALIVE_PACKET_SIZE
                if len == KEEP_ALIVE_PACKET_SIZE && message[0] == KEEP_ALIVE_TAG {
                    message.advance(1);
                    let sequence_floor = message.get_u32();
                    debug!("audio_output received keep alive");
                    jitter.reset_after_keepalive(sequence_floor);
                } else if len < HEADER_SIZE {
                    // The peer decides how many it sends, so only the first one is logged
                    // here and the total follows at the end.
                    if short_datagrams == 0 {
                        warn!(event = "audio_datagram_too_short", len);
                    }
                    short_datagrams += 1;
                } else {
                    let sequence_number = message.get_u32();
                    // A refused packet is no further loss. It was played already, or its
                    // gap was counted when its turn came.
                    jitter.insert_audio(sequence_number, message, Instant::now());
                }
            }
            Err(error) => {
                error!("audio_output error: {}", error);
                break Err(error.into());
            }
        }
    };
    if short_datagrams > 0 {
        warn!(event = "audio_datagrams_too_short", short_datagrams);
    }
    result
}
