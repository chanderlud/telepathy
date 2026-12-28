//! Per-handle room admission, publication and teardown. The manager and
//! controller share snapshots and signals, never the storage locks.
use crate::internal::Result;
use crate::internal::call::session_stopped_notice;
use crate::internal::call::slot::{CallId, CallSlot, EndNotice, Exclusive};
use crate::internal::error::ErrorKind;
use crate::internal::media::CapturePlan;
use crate::internal::messages::RoomMessage;
use iroh::PublicKey;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use tokio::select;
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

    pub(crate) fn begin_join<'a>(
        &'a self,
        members: &'a [PublicKey],
        operation: &CancellationToken,
    ) -> Result<PendingRoomJoin<'a>> {
        let authorized: HashSet<_> = members.iter().copied().collect();
        let hash = room_hash(&authorized);
        let cancel = operation.child_token();
        // Lock before taking the slot. Observers that see RoomCall must also
        // find the exact admission and cancellation handle in this same turn.
        let mut pending = self.pending();
        let owner = self
            .slot
            .acquire(Exclusive::Room)
            .ok_or(ErrorKind::CallAlreadyActive)?;
        let identity = RoomIdentity {
            hash,
            generation: self.next_generation.fetch_add(1, Relaxed).saturating_add(1),
        };
        let admission = Admission {
            identity,
            completion: CancellationToken::new(),
            capture: watch::Sender::new(None),
        };
        *pending = Some(UnpublishedJoin {
            owner,
            cancel: cancel.clone(),
            members: authorized,
            admission: Some(admission),
        });
        Ok(PendingRoomJoin {
            registry: self,
            identity,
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

    fn pending_for(&self, peer: &PublicKey) -> Result<Option<(RoomIdentity, CancellationToken)>> {
        let pending = self.pending();
        Ok(pending
            .as_ref()
            .filter(|join| self.slot.is_current(join.owner))
            .filter(|join| join.members.contains(peer))
            .and_then(|join| join.admission.as_ref())
            .map(|admission| (admission.identity, admission.completion.clone())))
    }

    fn pending_identity(&self, peer: &PublicKey) -> Result<Option<RoomIdentity>> {
        Ok(self.pending_for(peer)?.map(|(identity, _)| identity))
    }

    pub(crate) async fn admits(&self, peer: &PublicKey) -> Result<bool> {
        Ok(self.pending_for(peer)?.is_some() || self.contains(peer).await)
    }

    /// Resolves once neither the live room nor a join still being published has `peer`
    /// as a member.
    pub(crate) async fn no_longer_admits(&self, peer: &PublicKey) {
        loop {
            // Publication takes these locks in the same order, so a join cannot move
            // from pending to live between the two lookups.
            let scope = {
                let active = self.active.read().await;
                let live = live_room(&active)
                    .filter(|room| room.peers.contains(peer))
                    .map(|room| room.cancel.clone());
                match live {
                    Some(ended) => Some(ended),
                    None => self
                        .pending_for(peer)
                        .ok()
                        .flatten()
                        .map(|(_, published_or_revoked)| published_or_revoked),
                }
            };
            match scope {
                Some(changed) => changed.cancelled().await,
                None => return,
            }
        }
    }

    async fn active_capture_plan(
        &self,
        peer: &PublicKey,
        expected: RoomIdentity,
    ) -> Option<Arc<CapturePlan>> {
        self.live(|room| room.serves(peer, expected).then(|| room.capture.clone()))
            .await
    }

    /// The plan the `expected` room captures with. Waits for a join that has not read its
    /// settings yet. Returns `None` when that room is gone or the session stops.
    pub(crate) async fn await_capture_plan(
        &self,
        stop_session: &CancellationToken,
        peer: &PublicKey,
        expected: RoomIdentity,
    ) -> Result<Option<Arc<CapturePlan>>> {
        if let Some(capture) = self.active_capture_plan(peer, expected).await {
            return Ok(Some(capture));
        }
        let announced = self
            .pending()
            .as_ref()
            .filter(|join| join.members.contains(peer))
            .and_then(|join| join.admission.as_ref())
            .filter(|admission| admission.identity == expected)
            .map(|admission| admission.capture.subscribe());
        // The room can publish between the two lookups.
        let Some(mut announced) = announced else {
            return Ok(self.active_capture_plan(peer, expected).await);
        };
        select! {
            biased;
            _ = stop_session.cancelled() => Ok(None),
            // A join that ends without a plan drops the sender.
            capture = announced.wait_for(Option::is_some) => {
                Ok(capture.ok().and_then(|capture| capture.clone()))
            }
        }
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

    pub(crate) async fn incoming_for(&self, peer: &PublicKey) -> Result<Option<RoomIdentity>> {
        // Publication takes these locks in the same order. No gap between
        // looking up the live generation and checking pending admission.
        let active = self.active.read().await;
        match active.as_ref() {
            Some(_) => Ok(live_room(&active)
                .filter(|room| room.peers.contains(peer))
                .map(|room| room.identity)),
            None => self.pending_identity(peer),
        }
    }

    async fn handshake_for_peer(
        &self,
        peer: &PublicKey,
        expected: RoomIdentity,
    ) -> Option<(Sender<RoomMessage>, CancellationToken)> {
        self.live(|room| {
            room.serves(peer, expected)
                .then(|| (room.sender.clone(), room.cancel.clone()))
        })
        .await
    }

    pub(crate) async fn is_current_dial(&self, peer: &PublicKey, room_generation: u64) -> bool {
        self.active_for(peer)
            .await
            .is_some_and(|room| room.generation == room_generation)
    }

    pub(crate) async fn await_handshake(
        &self,
        stop_session: &CancellationToken,
        peer: &PublicKey,
        expected: RoomIdentity,
    ) -> Result<Option<(Sender<RoomMessage>, CancellationToken)>> {
        loop {
            if let Some(active) = self.handshake_for_peer(peer, expected).await {
                return Ok(Some(active));
            }
            if stop_session.is_cancelled() {
                return Ok(None);
            }

            let Some((identity, completion)) = self.pending_for(peer)? else {
                return Ok(self.handshake_for_peer(peer, expected).await);
            };
            if identity != expected {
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

/// The caller owns the slot until the controller has been registered. After
/// handoff, dropping the join signals the controller and leaves release to it.
pub(crate) struct PendingRoomJoin<'a> {
    registry: &'a RoomRegistry,
    identity: RoomIdentity,
    owner: CallId,
    members: &'a [PublicKey],
    cancel: CancellationToken,
    controller_spawned: bool,
    published: bool,
}

impl PendingRoomJoin<'_> {
    pub(crate) fn identity(&self) -> RoomIdentity {
        self.identity
    }

    pub(crate) fn owner(&self) -> CallId {
        self.owner
    }

    pub(crate) fn cancellation(&self) -> CancellationToken {
        self.cancel.clone()
    }

    pub(crate) fn controller_spawned(&mut self) {
        self.controller_spawned = true;
    }

    /// Lets legs that wait for this room's publication announce its plan.
    pub(crate) fn announce_capture(&self, capture: &Arc<CapturePlan>) {
        if let Some(admission) = self
            .registry
            .pending()
            .as_ref()
            .filter(|join| join.owner == self.owner)
            .and_then(|join| join.admission.as_ref())
        {
            admission.capture.send_replace(Some(capture.clone()));
        }
    }

    pub(crate) async fn publish(
        mut self,
        sender: Sender<RoomMessage>,
        cancel: CancellationToken,
        end_call: Arc<Notify>,
        capture: Arc<CapturePlan>,
    ) -> Option<RoomPublication> {
        let mut active = select! {
            guard = self.registry.active.write() => guard,
            _ = self.cancel.cancelled() => return None,
        };
        let mut pending = self.registry.pending();
        if self.cancel.is_cancelled()
            || pending.as_ref()?.owner != self.owner
            || !self.registry.slot.is_current(self.owner)
        {
            return None;
        }
        let previous = active.replace(RoomState {
            owner: self.owner,
            peers: self.members.to_vec(),
            sender,
            cancel,
            end_call,
            capture,
            identity: self.identity,
            stopped_with_manager: false,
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
        if !self.controller_spawned {
            self.registry.slot.end(self.owner, None);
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

/// Identifies the room of `members`. Every member computes it, and offers carry it, so its
/// value must not change. It takes a set, because a member listed twice would cancel itself
/// out.
pub(crate) fn room_hash(members: &HashSet<PublicKey>) -> u64 {
    members.iter().fold(0u64, |acc, peer| {
        let mut hasher = DefaultHasher::new();
        peer.hash(&mut hasher);
        acc ^ hasher.finish()
    })
}

fn live_room(active: &Option<RoomState>) -> Option<&RoomState> {
    active.as_ref().filter(|room| !room.cancel.is_cancelled())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::call::slot::CallSlotState;
    use crate::internal::frontend_events::FrontendEvents;
    use crate::internal::messages::AudioHeader;
    use futures_util::FutureExt;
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

    fn capture_plan() -> Arc<CapturePlan> {
        Arc::new(CapturePlan::new(
            None,
            None,
            0,
            AudioHeader {
                sample_rate: 48_000,
                codec_enabled: true,
                vbr: true,
                residual_bits: 4.0,
            },
        ))
    }

    #[tokio::test]
    async fn only_authorized_members_can_wait_for_the_exact_pending_hash() {
        let slot = CallSlot::default();
        let rooms = RoomRegistry::new(&slot);
        let peers = members();
        let outsider = SecretKey::generate().public();
        let operation = CancellationToken::new();
        let join = rooms.begin_join(&peers, &operation).unwrap();
        let identity = join.identity();
        assert_eq!(identity.hash, room_hash(&HashSet::from(peers)));
        assert_eq!(slot.snapshot().id(), join.owner());
        assert_eq!(rooms.pending_identity(&peers[0]).unwrap(), Some(identity));
        assert!(rooms.admits(&peers[1]).await.unwrap());
        assert!(!rooms.admits(&outsider).await.unwrap());
        assert!(
            rooms
                .await_handshake(&operation, &outsider, identity)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            rooms
                .await_handshake(
                    &operation,
                    &peers[0],
                    RoomIdentity {
                        hash: identity.hash ^ 1,
                        ..identity
                    }
                )
                .await
                .unwrap()
                .is_none()
        );

        assert!(
            matches!(rooms.begin_join(&[outsider], &operation), Err(e) if matches!(e.kind,ErrorKind::CallAlreadyActive))
        );
        assert_eq!(rooms.pending_identity(&peers[1]).unwrap(), Some(identity));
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

    /// Released apps compute these.
    #[test]
    fn the_hash_of_a_room_stays_what_other_versions_compute() {
        let member = |seed| SecretKey::from_bytes(&[seed; 32]).public();
        let hash_of = |seeds: &[u8]| room_hash(&seeds.iter().copied().map(member).collect());
        assert_eq!(hash_of(&[]), 0);
        assert_eq!(hash_of(&[1]), 0xfa2a_3642_cc9d_f5df);
        assert_eq!(hash_of(&[1, 2]), 0xf6f6_3a73_ae55_70c1);
        assert_eq!(hash_of(&[1, 2, 3]), 0xeec9_f0c6_c337_4e2e);
    }

    /// The other members compute the hash from their own copy of the list.
    #[test]
    fn a_member_listed_twice_does_not_change_the_room() {
        let rooms = RoomRegistry::new(&CallSlot::default());
        let [amara, bjorn] = members();
        let operation = CancellationToken::new();
        let hash_of =
            |list: &[PublicKey]| rooms.begin_join(list, &operation).unwrap().identity().hash;

        let once = hash_of(&[amara, bjorn]);

        assert_eq!(hash_of(&[amara, bjorn, bjorn]), once);
        assert_eq!(hash_of(&[bjorn, amara, bjorn, bjorn]), once);
        assert_ne!(hash_of(&[amara]), once);
    }

    #[tokio::test]
    async fn a_leg_that_negotiates_before_publication_gets_the_rooms_own_plan() {
        let rooms = RoomRegistry::new(&CallSlot::default());
        let peers = members();
        let operation = CancellationToken::new();
        let mut cx = Context::from_waker(Waker::noop());

        let abandoned = rooms.begin_join(&peers, &operation).unwrap();
        let identity = abandoned.identity();
        let mut leg = pin!(rooms.await_capture_plan(&operation, &peers[0], identity));
        assert!(leg.as_mut().poll(&mut cx).is_pending());
        drop(abandoned);
        assert!(
            leg.await.unwrap().is_none(),
            "the join ended without a plan"
        );

        let mut join = rooms.begin_join(&peers, &operation).unwrap();
        let identity = join.identity();
        let mut leg = pin!(rooms.await_capture_plan(&operation, &peers[0], identity));
        assert!(leg.as_mut().poll(&mut cx).is_pending());
        let plan = capture_plan();
        join.announce_capture(&plan);
        assert!(Arc::ptr_eq(&leg.await.unwrap().unwrap(), &plan));

        join.controller_spawned();
        let (sender, _receiver) = mpsc::channel(32);
        join.publish(
            sender,
            CancellationToken::new(),
            Arc::new(Notify::new()),
            plan.clone(),
        )
        .await
        .unwrap()
        .stop_previous();
        let published = rooms.await_capture_plan(&operation, &peers[1], identity);
        assert!(Arc::ptr_eq(&published.await.unwrap().unwrap(), &plan));
        let stale = RoomIdentity {
            generation: identity.generation - 1,
            ..identity
        };
        let stale = rooms.await_capture_plan(&operation, &peers[1], stale);
        assert!(stale.await.unwrap().is_none());
    }

    /// Two members never dial each other, so the one with the lower key has to.
    #[tokio::test]
    async fn a_member_dials_the_members_with_higher_keys_while_the_room_is_live() {
        let slot = CallSlot::default();
        let rooms = RoomRegistry::new(&slot);
        let mut peers = [(); 4].map(|()| SecretKey::generate().public());
        peers.sort_unstable();
        let [lowest, me, higher, highest] = peers;
        let operation = CancellationToken::new();
        let mut join = rooms.begin_join(&peers, &operation).unwrap();
        let (owner, generation) = (join.owner(), join.identity().generation);
        assert!(rooms.dial_targets(&me).await.is_none(), "not published yet");
        let (sender, _receiver) = mpsc::channel(32);
        join.controller_spawned();
        join.publish(
            sender,
            CancellationToken::new(),
            Arc::new(Notify::new()),
            capture_plan(),
        )
        .await
        .unwrap()
        .stop_previous();
        assert_eq!(rooms.current_generation().await, Some(generation));
        assert!(
            rooms.reconcile_requested().now_or_never().is_some(),
            "the manager is told to dial"
        );

        for (local, targets) in [
            (me, vec![higher, highest]),
            (lowest, vec![me, higher, highest]),
            (highest, vec![]),
        ] {
            let targets = targets.into_iter().collect();
            assert_eq!(
                rooms.dial_targets(&local).await,
                Some((generation, targets))
            );
        }

        // Its sessions are still a member's until the controller has cleaned up.
        assert!(rooms.end_call(owner).await);
        assert!(rooms.contains(&higher).await);
        assert!(!rooms.contains(&SecretKey::generate().public()).await);
        assert!(rooms.reconcile_requested().now_or_never().is_none());
        rooms.finish(generation, owner, None).await;
        assert!(!rooms.contains(&higher).await);
        assert!(
            rooms.reconcile_requested().now_or_never().is_some(),
            "the manager is told to stop dialing"
        );
    }

    #[tokio::test]
    async fn a_leg_that_is_not_the_pending_rooms_does_not_wait_for_its_plan() {
        let rooms = RoomRegistry::new(&CallSlot::default());
        let peers = members();
        let operation = CancellationToken::new();
        let join = rooms.begin_join(&peers, &operation).unwrap();
        let identity = join.identity();
        let earlier = RoomIdentity {
            generation: identity.generation - 1,
            ..identity
        };
        let outsider = SecretKey::generate().public();
        for (peer, expected) in [(outsider, identity), (peers[0], earlier)] {
            let plan = rooms.await_capture_plan(&operation, &peer, expected);
            assert!(matches!(plan.now_or_never(), Some(Ok(None))));
        }
    }

    #[tokio::test]
    async fn a_join_that_was_cancelled_or_lost_the_slot_is_never_published() {
        let slot = CallSlot::default();
        let rooms = RoomRegistry::new(&slot);
        let peers = members();
        let operation = CancellationToken::new();
        // Publication picks at random between a free lock and the cancellation.
        for round in 0..40 {
            let mut join = rooms.begin_join(&peers, &operation).unwrap();
            let owner = join.owner();
            join.controller_spawned();
            if round % 2 == 0 {
                join.cancellation().cancel();
            } else {
                assert!(slot.end(owner, None));
            }
            let (sender, _receiver) = mpsc::channel(32);

            let published = join.publish(
                sender,
                CancellationToken::new(),
                Arc::new(Notify::new()),
                capture_plan(),
            );

            assert!(published.await.is_none());
            assert_eq!(rooms.current_generation().await, None);
            assert!(!rooms.admits(&peers[0]).await.unwrap());
            slot.end(owner, None);
        }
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
        let (identity, completion) = rooms.pending_for(&peers[0]).unwrap().unwrap();
        let mut waiter = pin!(rooms.await_handshake(&operation, &peers[0], identity));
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
    async fn a_room_the_user_hung_up_on_is_not_offered_before_its_controller_hears_of_it() {
        let slot = CallSlot::default();
        let rooms = RoomRegistry::new(&slot);
        let peers = members();
        let operation = CancellationToken::new();
        let mut join = rooms.begin_join(&peers, &operation).unwrap();
        let owner = join.owner();
        let identity = join.identity();
        let (sender, _receiver) = mpsc::channel(32);
        let end_call = Arc::new(Notify::new());
        join.controller_spawned();
        join.publish(
            sender,
            CancellationToken::new(),
            end_call.clone(),
            capture_plan(),
        )
        .await
        .unwrap()
        .stop_previous();
        assert_eq!(rooms.active_for(&peers[1]).await, Some(identity));

        assert!(rooms.end_call(owner).await);

        assert_eq!(rooms.active_for(&peers[1]).await, None);
        assert_eq!(rooms.incoming_for(&peers[1]).await.unwrap(), None);
        assert!(rooms.dial_targets(&peers[0]).await.is_none());
        assert!(
            end_call.notified().now_or_never().is_some(),
            "the controller is told to end the room"
        );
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
        let identity = join.identity();
        let mut waiter = pin!(rooms.await_handshake(&operation, &peers[0], identity));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(waiter.as_mut().poll(&mut cx).is_pending());
        rooms.revoke_admission();
        let (sender, _receiver) = mpsc::channel(32);
        let generation = identity.generation;
        let cancel = CancellationToken::new();
        let end_call = Arc::new(Notify::new());
        join.controller_spawned();
        join.publish(
            sender.clone(),
            cancel.clone(),
            end_call.clone(),
            capture_plan(),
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
        assert_eq!(rooms.active_for(&peers[0]).await, Some(identity));
        assert!(rooms.end_call(owner).await);
        assert!(pin!(end_call.notified()).as_mut().poll(&mut cx).is_ready());
        rooms.reset_active().await;
        assert!(stop.is_cancelled());
        assert!(
            !rooms.clear_generation(generation).await,
            "the user had hung up before the manager stopped"
        );
        assert_eq!(rooms.current_generation().await, None);
    }

    /// A member is admitted from the start of a join, across its publication, until the
    /// room ends. Someone outside the room never is.
    #[tokio::test]
    async fn a_member_stays_admitted_from_the_join_until_the_room_ends() {
        let slot = CallSlot::default();
        let rooms = RoomRegistry::new(&slot);
        let peers = members();
        let outsider = SecretKey::generate().public();
        let mut cx = Context::from_waker(Waker::noop());
        assert!(
            pin!(rooms.no_longer_admits(&peers[0]))
                .poll(&mut cx)
                .is_ready(),
            "no room admits anyone before a join"
        );

        let operation = CancellationToken::new();
        let mut join = rooms.begin_join(&peers, &operation).unwrap();
        let mut member = pin!(rooms.no_longer_admits(&peers[0]));
        assert!(member.as_mut().poll(&mut cx).is_pending());
        assert!(
            pin!(rooms.no_longer_admits(&outsider))
                .poll(&mut cx)
                .is_ready()
        );

        let (sender, _receiver) = mpsc::channel(32);
        let cancel = CancellationToken::new();
        join.controller_spawned();
        join.publish(
            sender,
            cancel.clone(),
            Arc::new(Notify::new()),
            capture_plan(),
        )
        .await
        .unwrap()
        .stop_previous();
        assert!(
            member.as_mut().poll(&mut cx).is_pending(),
            "publication keeps the member admitted"
        );

        cancel.cancel();
        assert!(member.as_mut().poll(&mut cx).is_ready());
    }

    #[tokio::test]
    async fn an_abandoned_join_stops_admitting_its_members() {
        let slot = CallSlot::default();
        let rooms = RoomRegistry::new(&slot);
        let peers = members();
        let operation = CancellationToken::new();
        let mut cx = Context::from_waker(Waker::noop());

        let join = rooms.begin_join(&peers, &operation).unwrap();
        let mut dropped = pin!(rooms.no_longer_admits(&peers[1]));
        assert!(dropped.as_mut().poll(&mut cx).is_pending());
        drop(join);
        assert!(dropped.as_mut().poll(&mut cx).is_ready());

        let _join = rooms.begin_join(&peers, &operation).unwrap();
        let mut revoked = pin!(rooms.no_longer_admits(&peers[1]));
        assert!(revoked.as_mut().poll(&mut cx).is_pending());
        rooms.revoke_admission();
        assert!(revoked.as_mut().poll(&mut cx).is_ready());
    }

    #[tokio::test]
    async fn same_members_rejoin_rejects_old_handshake_leave_and_cleanup() {
        let slot = CallSlot::default();
        let rooms = RoomRegistry::new(&slot);
        let peers = members();
        let operation = CancellationToken::new();
        let mut first = rooms.begin_join(&peers, &operation).unwrap();
        let original = rooms.incoming_for(&peers[0]).await.unwrap().unwrap();
        let first_owner = first.owner();
        let mut stalled = pin!(rooms.await_handshake(&operation, &peers[0], original));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(stalled.as_mut().poll(&mut cx).is_pending());

        let (sender, receiver) = mpsc::channel(32);
        first.controller_spawned();
        first
            .publish(
                sender,
                CancellationToken::new(),
                Arc::new(Notify::new()),
                capture_plan(),
            )
            .await
            .unwrap()
            .stop_previous();
        let (old_sender, stop) = rooms
            .await_handshake(&operation, &peers[1], original)
            .await
            .unwrap()
            .unwrap();
        drop(receiver);
        stop.cancel();
        rooms.finish(original.generation, first_owner, None).await;

        let mut retry = rooms.begin_join(&peers, &operation).unwrap();
        let current = retry.identity();
        let owner = retry.owner();
        assert_eq!(original.hash, current.hash);
        assert!(current.generation > original.generation);
        let (sender, mut receiver) = mpsc::channel(32);
        retry.controller_spawned();
        retry
            .publish(
                sender,
                CancellationToken::new(),
                Arc::new(Notify::new()),
                capture_plan(),
            )
            .await
            .unwrap()
            .stop_previous();

        // Resume the old negotiation only after the replacement is visible.
        assert!(stalled.await.unwrap().is_none());
        assert!(
            old_sender
                .send(RoomMessage::Leave {
                    peer: peers[1],
                    connection_id: 17
                })
                .await
                .is_err()
        );
        assert!(matches!(
            receiver.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        rooms.finish(original.generation, first_owner, None).await;
        assert_eq!(slot.snapshot().id(), owner);
        assert_eq!(rooms.active_for(&peers[0]).await, Some(current));
        assert!(!rooms.is_current_dial(&peers[0], original.generation).await);
        assert!(rooms.is_current_dial(&peers[0], current.generation).await);
        rooms.finish(current.generation, owner, None).await;
        assert_eq!(slot.current(), CallSlotState::Idle);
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
        assert!(slot.end(first.owner(), None));
        let retry = rooms.begin_join(&peers, &operation).unwrap();
        let (_, retry_completion) = rooms.pending_for(&peers[0]).unwrap().unwrap();
        assert!(first_completion.is_cancelled());
        drop(first);
        assert_eq!(slot.snapshot().id(), retry.owner());
        assert_eq!(
            rooms.pending_identity(&peers[0]).unwrap(),
            Some(retry.identity())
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
        assert_eq!(slot.snapshot().id(), owner);
        assert!(!rooms.admits(&peers[0]).await.unwrap());
        assert!(slot.end(owner, None));
        let retry = rooms.begin_join(&peers, &operation).unwrap();
        assert_ne!(owner, retry.owner());
        assert!(!rooms.cancel_if_match(owner));
        assert!(!retry.cancellation().is_cancelled());
    }
    /// The drain of a manager lifetime and the shutdown both end the room, and its
    /// controller can take long to clean up.
    #[tokio::test]
    async fn a_room_reports_its_end_once_unless_the_user_hung_up_first() {
        const HANG_UP: bool = true;
        const MANAGER: bool = false;
        for (order, reports) in [
            (&[MANAGER][..], 1),
            (&[MANAGER, MANAGER], 1),
            (&[MANAGER, MANAGER, MANAGER], 1),
            (&[MANAGER, HANG_UP, MANAGER], 1),
            (&[HANG_UP], 0),
            (&[HANG_UP, MANAGER, MANAGER], 0),
        ] {
            let (events, mut heard) = FrontendEvents::recorded();
            let slot = CallSlot::new(events);
            let rooms = RoomRegistry::new(&slot);
            let peers = members();
            let mut join = rooms.begin_join(&peers, &CancellationToken::new()).unwrap();
            let (owner, generation) = (join.owner(), join.identity().generation);
            join.controller_spawned();
            let (sender, _receiver) = mpsc::channel(32);
            join.publish(
                sender,
                CancellationToken::new(),
                Arc::new(Notify::new()),
                capture_plan(),
            )
            .await
            .unwrap()
            .stop_previous();

            for hang_up in order {
                if *hang_up {
                    assert!(rooms.end_call(owner).await);
                } else {
                    rooms.reset_active().await;
                }
            }
            assert!(heard.call_states().is_empty(), "the room is not over yet");
            rooms.finish(generation, owner, None).await;
            rooms.reset_active().await;

            assert_eq!(heard.call_states().len(), reports, "{order:?}");
            assert_eq!(slot.current(), CallSlotState::Idle);
        }
    }
}
