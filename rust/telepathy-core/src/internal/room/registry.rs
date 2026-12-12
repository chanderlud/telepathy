//! Per-handle room admission, publication and teardown. The manager and
//! controller share snapshots and signals, never the storage locks.
use crate::internal::Result;
use crate::internal::call::slot::{CallSlot, CallSlotSnapshot, CallSlotState};
use crate::internal::error::ErrorKind;
use crate::internal::media::EarlyCallState;
use crate::internal::messages::RoomMessage;
use iroh::PublicKey;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use tokio::select;
use tokio::sync::{Notify, RwLock, mpsc::Sender};
use tokio_util::sync::CancellationToken;
use tracing::{error, info};

pub(crate) struct RoomRegistry {
    slot: CallSlot,
    pending: Mutex<Option<UnpublishedJoin>>,
    active: RwLock<Option<RoomState>>,
    next_generation: AtomicU64,
    reconcile: Notify,
}

struct UnpublishedJoin {
    owner: CallSlotSnapshot,
    cancel: CancellationToken,
    // A manager restart can revoke admission without ending the caller's join.
    admission: Option<Admission>,
}

struct Admission {
    members: HashSet<PublicKey>,
    hash: u64,
    completion: CancellationToken,
}

impl Drop for Admission {
    fn drop(&mut self) {
        // Both publication and revocation wake handshakes to recheck membership.
        self.completion.cancel();
    }
}

fn room_hash_for_peers(peers: &[PublicKey]) -> u64 {
    peers.iter().fold(0u64, |acc, peer| {
        let mut hasher = DefaultHasher::new();
        peer.hash(&mut hasher);
        acc ^ hasher.finish()
    })
}

struct RoomState {
    peers: Vec<PublicKey>,

    sender: Sender<RoomMessage>,

    cancel: CancellationToken,

    end_call: Arc<Notify>,

    early_state: EarlyCallState,

    /// Monotonic ownership token bumped every time a new room is established.
    generation: u64,
}

impl RoomState {
    /// Computes the room hash from the current member list
    fn room_hash(&self) -> u64 {
        room_hash_for_peers(&self.peers)
    }
}

/// Atomic snapshot of room-related values
pub(crate) struct RoomNegotiationSnapshot {
    pub(crate) local_room_hash: Option<u64>,
    pub(crate) is_in_room: bool,
    pub(crate) room_generation: u64,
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

    pub(crate) fn begin_join<'a>(
        &'a self,
        members: &'a [PublicKey],
        operation: &CancellationToken,
    ) -> Result<PendingRoomJoin<'a>> {
        let admission = Admission {
            members: members.iter().copied().collect(),
            hash: room_hash_for_peers(members),
            completion: CancellationToken::new(),
        };
        let cancel = operation.child_token();
        // Lock before taking the slot. Observers that see RoomCall must also
        // find the exact admission and cancellation handle in this same turn.
        let mut pending = self.pending();
        let owner = self
            .slot
            .try_acquire_with_snapshot(CallSlotState::RoomCall)?
            .ok_or(ErrorKind::CallAlreadyActive)?;
        *pending = Some(UnpublishedJoin {
            owner,
            cancel: cancel.clone(),
            admission: Some(admission),
        });
        Ok(PendingRoomJoin {
            registry: self,
            owner,
            cancel,
            members,
            controller_spawned: false,
            published: false,
        })
    }

    pub(crate) fn revoke_admission(&self) {
        if let Some(join) = self.pending().as_mut() {
            join.admission.take();
        }
    }

    pub(crate) fn cancel_unpublished(&self) {
        if let Some(join) = self.pending().as_ref() {
            join.cancel.cancel();
        }
    }

    fn cancel_if_match(&self, owner: CallSlotSnapshot) -> bool {
        if let Some(join) = self.pending().as_ref().filter(|join| join.owner == owner) {
            join.cancel.cancel();
            return true;
        }
        false
    }

    pub(crate) async fn end_call(&self, owner: CallSlotSnapshot) -> bool {
        if self.cancel_if_match(owner) {
            return true;
        }
        if let Some(room) = self.active.read().await.as_ref()
            && self.slot.snapshot().ok() == Some(owner)
        {
            room.end_call.notify_one();
            return true;
        }
        false
    }

    fn pending_for(&self, peer: &PublicKey) -> Result<Option<(u64, CancellationToken)>> {
        let pending = self.pending();
        let owner = self.slot.snapshot()?;
        Ok(pending
            .as_ref()
            .filter(|join| join.owner == owner)
            .and_then(|join| join.admission.as_ref())
            .filter(|admission| admission.members.contains(peer))
            .map(|admission| (admission.hash, admission.completion.clone())))
    }

    pub(crate) fn pending_hash(&self, peer: &PublicKey) -> Result<Option<u64>> {
        Ok(self.pending_for(peer)?.map(|(hash, _)| hash))
    }

    pub(crate) async fn admits(&self, peer: &PublicKey) -> Result<bool> {
        Ok(self.pending_for(peer)?.is_some() || self.contains(peer).await)
    }

    pub(crate) async fn early_state(&self) -> Option<EarlyCallState> {
        self.active
            .read()
            .await
            .as_ref()
            .map(|state| state.early_state.clone())
    }

    pub(crate) fn next_generation(&self) -> u64 {
        self.next_generation.fetch_add(1, Relaxed).saturating_add(1)
    }

    pub(crate) fn request_reconcile(&self) {
        self.reconcile.notify_one();
    }

    pub(crate) async fn reconcile_requested(&self) {
        self.reconcile.notified().await;
    }

    pub(crate) async fn reset_active(&self) {
        if let Some(state) = self.active.write().await.take() {
            state.end_call.notify_one();
            state.cancel.cancel();
        }
    }

    pub(crate) async fn clear_generation(&self, room_generation: u64) {
        // Clear `room_state` only if it's still the currently installed generation.
        {
            let mut room_guard = self.active.write().await;
            if room_guard
                .as_ref()
                .is_some_and(|state| state.generation == room_generation)
            {
                let _ = room_guard.take();
            } else {
                info!(
                    event = "room_state_take_skipped_stale_generation",
                    room.generation = room_generation
                );
            }
        }
        self.request_reconcile();
    }

    pub(crate) async fn dial_targets(
        &self,
        local_peer: &PublicKey,
    ) -> Option<(u64, HashSet<PublicKey>)> {
        self.active.read().await.as_ref().and_then(|state| {
            (!state.cancel.is_cancelled()).then(|| {
                (
                    state.generation,
                    state
                        .peers
                        .iter()
                        .copied()
                        .filter(|peer| peer != local_peer && local_peer < peer)
                        .collect::<HashSet<_>>(),
                )
            })
        })
    }

    /// Returns the generation of the currently installed `RoomState`, or
    /// `None` if no room is active.
    pub(crate) async fn current_generation(&self) -> Option<u64> {
        self.active.read().await.as_ref().map(|s| s.generation)
    }

    pub(crate) async fn contains(&self, peer_id: &PublicKey) -> bool {
        self.active
            .read()
            .await
            .as_ref()
            .is_some_and(|room| room.peers.contains(peer_id))
    }

    pub(crate) async fn room_hash(&self) -> Option<u64> {
        self.active
            .read()
            .await
            .as_ref()
            .map(|state| state.room_hash())
    }

    /// Atomic snapshot of `(local_room_hash, is_in_room_for_peer, room_generation)`
    pub(crate) async fn snapshot_for_peer(&self, peer_id: &PublicKey) -> RoomNegotiationSnapshot {
        let room_guard = self.active.read().await;
        match room_guard.as_ref() {
            Some(state) => RoomNegotiationSnapshot {
                local_room_hash: Some(state.room_hash()),
                is_in_room: state.peers.contains(peer_id),
                room_generation: state.generation,
            },
            None => RoomNegotiationSnapshot {
                local_room_hash: None,
                is_in_room: false,
                room_generation: 0,
            },
        }
    }

    /// Atomic snapshot of `(sender, cancel)` for the current `room_state`,
    /// or `None` if no room is currently active.
    async fn handshake_for_peer(
        &self,
        peer: &PublicKey,
        expected_room_hash: u64,
    ) -> Option<(Sender<RoomMessage>, CancellationToken)> {
        self.active
            .read()
            .await
            .as_ref()
            .filter(|state| state.peers.contains(peer) && state.room_hash() == expected_room_hash)
            .map(|s| (s.sender.clone(), s.cancel.clone()))
    }

    pub(crate) async fn generation_for_peer(
        &self,
        peer: &PublicKey,
        expected_room_hash: u64,
    ) -> Option<u64> {
        self.active
            .read()
            .await
            .as_ref()
            .filter(|state| {
                !state.cancel.is_cancelled()
                    && state.peers.contains(peer)
                    && state.room_hash() == expected_room_hash
            })
            .map(|state| state.generation)
    }

    pub(crate) async fn is_current_dial(&self, peer: &PublicKey, room_generation: u64) -> bool {
        self.active.read().await.as_ref().is_some_and(|state| {
            !state.cancel.is_cancelled()
                && state.generation == room_generation
                && state.peers.contains(peer)
        })
    }

    pub(crate) async fn await_handshake(
        &self,
        stop_session: &CancellationToken,
        peer: &PublicKey,
        expected_room_hash: u64,
    ) -> Result<Option<(Sender<RoomMessage>, CancellationToken)>> {
        loop {
            if let Some(active) = self.handshake_for_peer(peer, expected_room_hash).await {
                return Ok(Some(active));
            }
            if stop_session.is_cancelled() {
                return Ok(None);
            }

            let Some((hash, completion)) = self.pending_for(peer)? else {
                return Ok(self.handshake_for_peer(peer, expected_room_hash).await);
            };
            if hash != expected_room_hash {
                return Ok(None);
            }
            select! {
                biased;
                _ = stop_session.cancelled() => return Ok(None),
                _ = completion.cancelled() => {}
            }
        }
    }
}

/// The caller owns the slot until the controller has been registered. After
/// handoff, dropping the join signals the controller and leaves release to it.
pub(crate) struct PendingRoomJoin<'a> {
    registry: &'a RoomRegistry,
    owner: CallSlotSnapshot,
    members: &'a [PublicKey],
    cancel: CancellationToken,
    controller_spawned: bool,
    published: bool,
}

impl PendingRoomJoin<'_> {
    pub(crate) fn owner(&self) -> CallSlotSnapshot {
        self.owner
    }

    pub(crate) fn cancellation(&self) -> CancellationToken {
        self.cancel.clone()
    }

    pub(crate) fn controller_spawned(&mut self) {
        self.controller_spawned = true;
    }

    pub(crate) async fn publish(
        mut self,
        generation: u64,
        sender: Sender<RoomMessage>,
        cancel: CancellationToken,
        end_call: Arc<Notify>,
        early_state: EarlyCallState,
    ) -> Option<RoomPublication> {
        let mut active = select! {
            guard = self.registry.active.write() => guard,
            _ = self.cancel.cancelled() => return None,
        };
        let mut pending = self.registry.pending();
        if self.cancel.is_cancelled()
            || pending.as_ref()?.owner != self.owner
            || self.registry.slot.snapshot().ok() != Some(self.owner)
        {
            return None;
        }
        let previous = active.replace(RoomState {
            peers: self.members.to_vec(),
            sender,
            cancel,
            end_call,
            early_state,
            generation,
        });
        self.published = true;
        pending.take();
        drop(pending);
        drop(active);
        self.registry.request_reconcile();
        Some(RoomPublication(previous))
    }
}

impl Drop for PendingRoomJoin<'_> {
    fn drop(&mut self) {
        if self.published {
            return;
        }
        self.cancel.cancel();
        let mut pending = self.registry.pending();
        if pending
            .as_ref()
            .is_some_and(|join| join.owner == self.owner)
        {
            pending.take();
        }
        if !self.controller_spawned
            && let Err(error) = self.registry.slot.release_if_match(self.owner)
        {
            error!(event = "room_join_drop_slot_release_failed", %error);
        }
    }
}

/// Retain the prior generation until the publication acknowledgement.
pub(crate) struct RoomPublication(Option<RoomState>);

impl RoomPublication {
    pub(crate) fn stop_previous(self) {
        if let Some(previous) = self.0 {
            previous.cancel.cancel();
            previous.end_call.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::messages::AudioHeader;
    use iroh::SecretKey;
    use std::pin::pin;
    use std::task::{Context, Waker};
    use tokio::sync::mpsc;

    fn members() -> [PublicKey; 2] {
        [
            SecretKey::generate().public(),
            SecretKey::generate().public(),
        ]
    }

    fn early_state(peer: PublicKey) -> EarlyCallState {
        EarlyCallState {
            peer,
            local_configuration: AudioHeader {
                sample_rate: 48_000,
                codec_enabled: true,
                vbr: true,
                residual_bits: 4.0,
            },
            remote_configuration: AudioHeader::default(),
        }
    }

    #[tokio::test]
    async fn only_authorized_members_can_wait_for_the_exact_pending_hash() {
        let slot = CallSlot::default();
        let rooms = RoomRegistry::new(&slot);
        let peers = members();
        let outsider = SecretKey::generate().public();
        let operation = CancellationToken::new();
        let join = rooms.begin_join(&peers, &operation).unwrap();
        let hash = room_hash_for_peers(&[peers[1], peers[0]]);
        assert_eq!(slot.snapshot().unwrap(), join.owner());
        assert_eq!(rooms.pending_hash(&peers[0]).unwrap(), Some(hash));
        assert!(rooms.admits(&peers[1]).await.unwrap());
        assert!(!rooms.admits(&outsider).await.unwrap());
        assert!(
            rooms
                .await_handshake(&operation, &outsider, hash)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            rooms
                .await_handshake(&operation, &peers[0], hash ^ 1)
                .await
                .unwrap()
                .is_none()
        );

        assert!(
            matches!(rooms.begin_join(&[outsider], &operation), Err(e) if matches!(e.kind,ErrorKind::CallAlreadyActive))
        );
        assert_eq!(rooms.pending_hash(&peers[1]).unwrap(), Some(hash));
        assert_eq!(rooms.current_generation().await, None);
        let cancel = join.cancellation();
        let owner = join.owner();
        drop(join);
        assert!(cancel.is_cancelled());
        assert!(!operation.is_cancelled());
        assert!(!rooms.cancel_if_match(owner));
        assert!(!rooms.admits(&peers[1]).await.unwrap());
        assert_eq!(slot.current(), CallSlotState::Idle);
    }

    // A manager teardown can run between shutdown cancelling the manager
    // and sweeping unpublished joins. The sweep must still find the join.
    #[tokio::test]
    async fn unpublished_join_stays_cancellable_after_manager_teardown_takes_admission() {
        let slot = CallSlot::default();
        let rooms = RoomRegistry::new(&slot);
        let peers = members();
        let operation = CancellationToken::new();
        let join = rooms.begin_join(&peers, &operation).unwrap();
        let first = join.owner();
        let (hash, completion) = rooms.pending_for(&peers[0]).unwrap().unwrap();
        let mut waiter = pin!(rooms.await_handshake(&operation, &peers[0], hash));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(waiter.as_mut().poll(&mut cx).is_pending());
        rooms.revoke_admission();
        assert!(completion.is_cancelled());
        assert!(matches!(
            waiter.as_mut().poll(&mut cx),
            std::task::Poll::Ready(Ok(None))
        ));
        assert!(!rooms.admits(&peers[0]).await.unwrap());
        assert!(!join.cancellation().is_cancelled());
        rooms.cancel_unpublished();
        assert!(join.cancellation().is_cancelled());
        drop(join);

        let retry = rooms.begin_join(&peers, &operation).unwrap();
        rooms.revoke_admission();
        assert!(!rooms.end_call(first).await);
        assert!(!retry.cancellation().is_cancelled());
        assert!(rooms.end_call(retry.owner()).await);
        assert!(retry.cancellation().is_cancelled());
    }

    #[tokio::test]
    async fn handshake_rechecks_active_membership_after_revocation_and_publication() {
        let slot = CallSlot::default();
        let rooms = RoomRegistry::new(&slot);
        let peers = members();
        let operation = CancellationToken::new();
        let mut join = rooms.begin_join(&peers, &operation).unwrap();
        let owner = join.owner();
        let join_cancel = join.cancellation();
        let hash = room_hash_for_peers(&peers);
        let mut waiter = pin!(rooms.await_handshake(&operation, &peers[0], hash));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(waiter.as_mut().poll(&mut cx).is_pending());
        rooms.revoke_admission();
        let (sender, _receiver) = mpsc::channel(32);
        let generation = rooms.next_generation();
        let cancel = CancellationToken::new();
        let end_call = Arc::new(Notify::new());
        join.controller_spawned();
        join.publish(
            generation,
            sender.clone(),
            cancel.clone(),
            end_call.clone(),
            early_state(peers[0]),
        )
        .await
        .unwrap()
        .stop_previous();
        let std::task::Poll::Ready(Ok(Some((active, stop)))) = waiter.as_mut().poll(&mut cx) else {
            panic!("waiting handshake must find the published room");
        };
        assert!(sender.same_channel(&active));
        rooms.cancel_unpublished();
        assert!(!rooms.cancel_if_match(owner));
        assert!(!join_cancel.is_cancelled());
        rooms.clear_generation(generation.wrapping_sub(1)).await;
        assert_eq!(
            rooms.generation_for_peer(&peers[0], hash).await,
            Some(generation)
        );
        assert!(rooms.end_call(owner).await);
        assert!(pin!(end_call.notified()).as_mut().poll(&mut cx).is_ready());
        rooms.reset_active().await;
        assert!(stop.is_cancelled());
        assert_eq!(rooms.current_generation().await, None);
    }

    #[test]
    fn late_drop_after_controller_setup_failure_preserves_replacement_admission() {
        let slot = CallSlot::default();
        let rooms = RoomRegistry::new(&slot);
        let peers = members();
        let operation = CancellationToken::new();
        let mut first = rooms.begin_join(&peers, &operation).unwrap();
        first.controller_spawned();
        let (_, first_completion) = rooms.pending_for(&peers[0]).unwrap().unwrap();

        // A failed controller can release the slot before the caller observes
        // the closed ready channel and drops its guard.
        assert!(slot.release_if_match(first.owner()).unwrap());
        let retry = rooms.begin_join(&peers, &operation).unwrap();
        let (_, retry_completion) = rooms.pending_for(&peers[0]).unwrap().unwrap();
        assert!(first_completion.is_cancelled());
        drop(first);
        assert_eq!(slot.snapshot().unwrap(), retry.owner());
        assert_eq!(
            rooms.pending_hash(&peers[0]).unwrap(),
            Some(room_hash_for_peers(&peers))
        );
        assert!(!retry_completion.is_cancelled());
        assert!(!retry.cancellation().is_cancelled());
        rooms.cancel_unpublished();
        assert!(retry.cancellation().is_cancelled());
    }

    #[tokio::test]
    async fn dropped_join_after_handoff_leaves_release_to_its_controller() {
        let slot = CallSlot::default();
        let rooms = RoomRegistry::new(&slot);
        let peers = members();
        let operation = CancellationToken::new();
        let mut join = rooms.begin_join(&peers, &operation).unwrap();
        let owner = join.owner();
        let cancel = join.cancellation();
        join.controller_spawned();
        drop(join);
        assert!(cancel.is_cancelled());
        assert_eq!(slot.snapshot().unwrap(), owner);
        assert!(!rooms.admits(&peers[0]).await.unwrap());
        assert!(slot.release_if_match(owner).unwrap());
        let retry = rooms.begin_join(&peers, &operation).unwrap();
        assert_ne!(owner, retry.owner());
        assert!(!rooms.cancel_if_match(owner));
        assert!(!retry.cancellation().is_cancelled());
    }
}
