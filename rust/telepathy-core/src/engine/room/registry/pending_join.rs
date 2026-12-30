use super::{Admission, RoomIdentity, RoomRegistry, RoomState, UnpublishedJoin, room_hash};
use crate::engine::Result;
use crate::engine::call::slot::{CallId, Exclusive};
use crate::engine::error::ErrorKind;
use crate::engine::media::CapturePlan;
use crate::engine::session::messages::RoomMessage;
use iroh::PublicKey;
use std::collections::HashSet;
use std::sync::{Arc, atomic::Ordering::Relaxed};
use tokio::select;
use tokio::sync::{Notify, mpsc::Sender, watch};
use tokio_util::sync::CancellationToken;

impl RoomRegistry {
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
