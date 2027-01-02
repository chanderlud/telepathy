//! Per-handle room admission, publication and teardown. The manager and
//! controller share snapshots and signals, never the storage locks.

mod admission;
mod pending_join;

use crate::engine::call::session_stopped_notice;
use crate::engine::call::slot::{CallId, CallSlot, EndNotice};
use crate::engine::media::CapturePlan;
use crate::engine::session::messages::RoomMessage;
use iroh::PublicKey;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hasher};
use std::sync::{Arc, Mutex, MutexGuard, atomic::AtomicU64};
use tokio::sync::{Notify, RwLock, mpsc::Sender, watch};
use tokio_util::sync::CancellationToken;
use tracing::info;

pub(crate) struct RoomRegistry {
    slot: CallSlot,
    pending: Mutex<Option<UnpublishedJoin>>,
    active: RwLock<Option<RoomState>>,
    next_generation: AtomicU64,
    reconcile: Notify,
}

impl RoomRegistry {
    pub(crate) fn new(slot: &CallSlot) -> Self {
        Self {
            slot: slot.clone(),
            pending: Mutex::default(),
            active: RwLock::default(),
            next_generation: AtomicU64::default(),
            reconcile: Notify::new(),
        }
    }

    fn pending(&self) -> MutexGuard<'_, Option<UnpublishedJoin>> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn cancel_if_match(&self, owner: CallId) -> bool {
        if let Some(join) = self.pending().as_ref().filter(|join| join.owner == owner) {
            join.cancel.cancel();
            return true;
        }
        false
    }

    pub(crate) async fn end_call(&self, owner: CallId) -> bool {
        if self.cancel_if_match(owner) {
            return true;
        }
        if let Some(room) = self.active.read().await.as_ref()
            && self.slot.is_current(owner)
        {
            // The room stops being live at the hang-up. Otherwise a reconcile could still
            // offer it to a member that left, whose next room would take the offer.
            room.cancel.cancel();
            room.end_call.notify_one();
            return true;
        }
        false
    }

    /// Ends the live room or the join that has `peer` as a member, and returns its call.
    pub(crate) async fn end_with_member(&self, peer: &PublicKey) -> Option<CallId> {
        let owner = self.call_with_member(peer).await?;
        self.end_call(owner).await;
        Some(owner)
    }

    async fn call_with_member(&self, peer: &PublicKey) -> Option<CallId> {
        // Publication takes these locks in the same order, so a join cannot move from
        // pending to live between the two lookups.
        let active = self.active.read().await;
        let joining = self
            .pending()
            .as_ref()
            .filter(|join| join.members.contains(peer))
            .map(|join| join.owner);
        joining.or_else(|| {
            active
                .as_ref()
                .filter(|room| room.peers.contains(peer))
                .map(|room| room.owner)
        })
    }

    /// Reads the live room. A room that is ending stays installed until its
    /// controller has cleaned up, and is not live any more.
    async fn live<T>(&self, read: impl FnOnce(&RoomState) -> Option<T>) -> Option<T> {
        let active = self.active.read().await;
        live_room(&active).and_then(read)
    }

    pub(crate) fn request_reconcile(&self) {
        self.reconcile.notify_one();
    }

    pub(crate) async fn reconcile_requested(&self) {
        self.reconcile.notified().await;
    }

    /// Ends the room with the manager lifetime that served it. The frontend hears of it from
    /// the controller, unless the user hung up before.
    pub(crate) async fn reset_active(&self) {
        if let Some(state) = self.active.write().await.as_mut() {
            state.stopped_with_manager |= !state.cancel.is_cancelled();
            state.end_call.notify_one();
            state.cancel.cancel();
        }
    }

    pub(super) async fn finish(&self, generation: u64, owner: CallId, notice: Option<EndNotice>) {
        let stopped_with_manager = self.clear_generation(generation).await;
        let notice = notice.or_else(|| stopped_with_manager.then(session_stopped_notice));
        self.slot.end(owner, notice);
    }

    /// Returns whether the room had ended with its manager lifetime.
    async fn clear_generation(&self, room_generation: u64) -> bool {
        let cleared = self
            .active
            .write()
            .await
            .take_if(|state| state.identity.generation == room_generation);
        if cleared.is_none() {
            info!(
                event = "room_state_take_skipped_stale_generation",
                room.generation = room_generation
            );
        }
        self.request_reconcile();
        cleared.is_some_and(|state| state.stopped_with_manager)
    }

    pub(crate) async fn dial_targets(
        &self,
        local_peer: &PublicKey,
    ) -> Option<(u64, HashSet<PublicKey>)> {
        self.live(|room| {
            let targets = room
                .peers
                .iter()
                .copied()
                .filter(|peer| peer != local_peer && local_peer < peer)
                .collect();
            Some((room.identity.generation, targets))
        })
        .await
    }

    pub(crate) async fn current_generation(&self) -> Option<u64> {
        self.active
            .read()
            .await
            .as_ref()
            .map(|s| s.identity.generation)
    }

    /// Whether `peer_id` is a member of the installed room, also while that room is
    /// ending, so its sessions are still recognized as a member's.
    pub(crate) async fn contains(&self, peer_id: &PublicKey) -> bool {
        self.active
            .read()
            .await
            .as_ref()
            .is_some_and(|room| room.peers.contains(peer_id))
    }

    pub(crate) async fn active_for(&self, peer: &PublicKey) -> Option<RoomIdentity> {
        self.live(|room| room.peers.contains(peer).then_some(room.identity))
            .await
    }

    pub(crate) async fn wait_until_ended(&self, expected: RoomIdentity) {
        let cancel = self
            .live(|room| (room.identity == expected).then(|| room.cancel.clone()))
            .await;
        if let Some(cancel) = cancel {
            cancel.cancelled().await;
        }
    }

    pub(crate) async fn is_current_dial(&self, peer: &PublicKey, room_generation: u64) -> bool {
        self.active_for(peer)
            .await
            .is_some_and(|room| room.generation == room_generation)
    }
}

struct UnpublishedJoin {
    owner: CallId,
    cancel: CancellationToken,
    members: HashSet<PublicKey>,
    // A manager restart can revoke admission without ending the caller's join.
    admission: Option<Admission>,
}

struct Admission {
    identity: RoomIdentity,
    completion: CancellationToken,
    /// What the room captures with, once the join has read the settings. A leg
    /// that negotiates before publication waits for it.
    capture: watch::Sender<Option<Arc<CapturePlan>>>,
}

impl Drop for Admission {
    fn drop(&mut self) {
        // Both publication and revocation wake handshakes to recheck membership.
        self.completion.cancel();
    }
}

struct RoomState {
    owner: CallId,

    peers: Vec<PublicKey>,

    sender: Sender<RoomMessage>,

    cancel: CancellationToken,

    end_call: Arc<Notify>,

    capture: Arc<CapturePlan>,

    identity: RoomIdentity,

    stopped_with_manager: bool,
}

impl RoomState {
    /// Whether this is the room `expected` names and `peer` is in it.
    fn serves(&self, peer: &PublicKey, expected: RoomIdentity) -> bool {
        self.identity == expected && self.peers.contains(peer)
    }
}

/// Only the member hash travels on the wire. The generation pins local
/// negotiation to one join even when the same members immediately rejoin.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RoomIdentity {
    pub(crate) hash: u64,
    pub(crate) generation: u64,
}

/// Identifies the room of `members`. Every member computes it, and offers carry it, so its
/// value must not change. It takes a set, because a member listed twice would cancel itself
/// out.
pub(crate) fn room_hash(members: &HashSet<PublicKey>) -> u64 {
    members.iter().fold(0u64, |acc, peer| {
        let mut hasher = DefaultHasher::new();
        // What `peer.hash` writes on a 64-bit system. In a browser it writes the length in
        // 32 bits, and no room had the same hash there as in the installed apps.
        let bytes = peer.as_bytes();
        hasher.write_u64(bytes.len() as u64);
        hasher.write(bytes);
        acc ^ hasher.finish()
    })
}

fn live_room(active: &Option<RoomState>) -> Option<&RoomState> {
    active.as_ref().filter(|room| !room.cancel.is_cancelled())
}

#[cfg(test)]
mod tests;
