use super::packet::{KEEP_ALIVE_TAG, is_keep_alive_payload, prepare_packet};
use crate::engine::KEEP_ALIVE;
use crate::engine::error::Error;
use crate::engine::media::devices::InputRoute;
use crate::engine::runtime::SoundBacklog;
use bytes::Bytes;
use iroh::endpoint::Connection;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use tokio::select;
#[cfg(not(target_family = "wasm"))]
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::debug;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::timeout;

pub(crate) trait TelepathyConnection {
    fn send(&mut self, packet: Bytes) -> usize;
}

/// A peer's connection and the sound that waits for it.
pub(super) struct Leg {
    pub(super) connection: Connection,
    backlog: SoundBacklog,
}

impl Leg {
    pub(super) fn new(connection: Connection) -> Self {
        Self {
            connection,
            backlog: SoundBacklog::default(),
        }
    }

    /// Returns whether the connection is still usable. A frame is left out while older ones
    /// wait too long, and the listener hears that as loss.
    pub(super) fn send(&mut self, packet: Bytes, is_keep_alive: bool) -> bool {
        if !is_keep_alive && self.backlog.is_full(&self.connection) {
            return self.connection.close_reason().is_none();
        }
        self.connection.send_datagram(packet).is_ok()
    }
}

pub(crate) struct ConstConnection {
    leg: Leg,

    sequence_number: Arc<AtomicU32>,
}

impl ConstConnection {
    pub(crate) fn new(connection: Connection, sequence_number: Arc<AtomicU32>) -> Self {
        Self {
            leg: Leg::new(connection),
            sequence_number,
        }
    }
}

impl TelepathyConnection for ConstConnection {
    fn send(&mut self, packet: Bytes) -> usize {
        let is_keep_alive = is_keep_alive_payload(packet.as_ref());
        let sequence_number = if is_keep_alive {
            self.sequence_number.load(Relaxed)
        } else {
            self.sequence_number.fetch_add(1, Relaxed)
        };
        let packet = prepare_packet(packet, sequence_number, is_keep_alive);
        self.leg.send(packet, is_keep_alive) as usize
    }
}

pub(crate) async fn audio_input<S: TelepathyConnection>(
    mut input_receiver: InputRoute,
    mut sockets: S,
    cancel: CancellationToken,
) -> Result<(), Error> {
    let keep_alive = Bytes::from_static(&[KEEP_ALIVE_TAG]);

    loop {
        let message = select! {
            message = timeout(KEEP_ALIVE, input_receiver.recv()) => message,
            _ = cancel.cancelled() => {
                debug!("audio_input ended with cancellation");
                break Ok(());
            }
        };

        match message {
            // send the frame to all connections, dropping any that error
            Ok(Some(frame)) => sockets.send(frame),
            Ok(_) => {
                debug!("audio_input ended with input shutdown");
                break Ok(());
            }
            // send keep alive during extended silence
            Err(_) => sockets.send(keep_alive.clone()),
        };
    }
}
