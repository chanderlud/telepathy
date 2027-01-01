use super::packet::{is_keep_alive_payload, prepare_packet};
use super::uplink::{Leg, TelepathyConnection};
use bytes::Bytes;
use iroh::endpoint::Connection;
use std::mem;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use tracing::info;

pub(crate) type SharedConnections = Arc<RoomConnectionRegistry>;

/// Changes to a room's audio connections that the uplink has not applied yet. Connections
/// are told apart by [`Connection::stable_id`], a heap address that is unique only among
/// live connections. A removal therefore holds the `Connection`, which keeps a reconnect
/// from getting the same address.
#[derive(Default)]
pub(crate) struct RoomConnectionRegistry {
    /// Changes the uplink has not applied yet, oldest first. A member can leave and rejoin
    /// on one connection before the uplink sends again, so the order decides.
    changes: Mutex<Vec<LegChange>>,
}

impl RoomConnectionRegistry {
    pub(crate) fn push(&self, connection: Connection) {
        self.changes
            .lock()
            .unwrap()
            .push(LegChange::Added(connection));
    }

    pub(crate) fn remove(&self, connection: &Connection) {
        let mut changes = self.changes.lock().unwrap();
        // Only the removal matters now, so a muted room does not collect changes for a
        // member that keeps leaving and rejoining.
        changes.retain(|change| {
            let (LegChange::Added(changed) | LegChange::Removed(changed)) = change;
            changed.stable_id() != connection.stable_id()
        });
        changes.push(LegChange::Removed(connection.clone()));
    }

    fn take_changes(&self) -> Vec<LegChange> {
        mem::take(&mut *self.changes.lock().unwrap())
    }
}

enum LegChange {
    Added(Connection),
    Removed(Connection),
}

pub(crate) struct DynamicConnection {
    new_connections: SharedConnections,

    legs: Vec<Leg>,

    /// One sequence for all room peers. A peer that joins late starts at a high number,
    /// so `AudioJitterBuffer` anchors playout at the first packet it sees.
    sequence_number: Arc<AtomicU32>,
}

impl DynamicConnection {
    pub(crate) fn new(new_connections: SharedConnections, sequence_number: Arc<AtomicU32>) -> Self {
        Self {
            new_connections,
            legs: Vec::new(),
            sequence_number,
        }
    }
}

impl TelepathyConnection for DynamicConnection {
    fn send(&mut self, packet: &Bytes) -> usize {
        for change in self.new_connections.take_changes() {
            match change {
                LegChange::Added(connection) => self.legs.push(Leg::new(connection)),
                LegChange::Removed(removed) => self
                    .legs
                    .retain(|leg| leg.connection.stable_id() != removed.stable_id()),
            }
        }
        if self.legs.is_empty() {
            return 0;
        }

        let is_keep_alive = is_keep_alive_payload(packet.as_ref());
        let sequence_number = self.sequence_number.load(Relaxed);
        // Every member gets the same packet, so it is built once and shared.
        let packet = prepare_packet(packet, sequence_number, is_keep_alive);
        self.legs.retain_mut(|leg| {
            let usable = leg.send(packet.clone(), is_keep_alive);
            if !usable {
                info!(
                    connection.id = leg.connection.stable_id(),
                    "audio_input dropping socket"
                );
            }
            usable
        });
        let successful_sends = self.legs.len();

        if successful_sends > 0 && !is_keep_alive {
            self.sequence_number.fetch_add(1, Relaxed);
        }
        successful_sends
    }
}
