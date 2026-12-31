use super::SessionState;
use std::sync::Arc;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};

impl SessionState {
    pub(crate) fn can_restore_room_predecessor(&self) -> bool {
        !self.stop_session.is_cancelled() && !self.is_finished()
    }

    pub(crate) fn admit_to_room(&self, generation: u64) {
        self.room_admission.store(generation, Relaxed);
    }

    pub(crate) fn is_admitted_to_room(&self, generation: u64) -> bool {
        self.room_admission.load(Relaxed) == generation
    }

    pub(crate) fn leave_room(&self, generation: u64) {
        _ = self
            .room_admission
            .compare_exchange(generation, 0, Relaxed, Relaxed);
    }

    pub(crate) fn notify_room_reconcile(&self, generation: u64) {
        self.reconcile_room_generation.store(generation, Release);
        self.reconcile_room_call.notify_one();
    }

    pub(crate) fn take_room_reconcile_generation(&self) -> Option<u64> {
        match self.reconcile_room_generation.swap(0, Acquire) {
            0 => None,
            generation => Some(generation),
        }
    }

    /// Drops a request to offer the room `ended` that arrived while this session was in it.
    /// The idle loop would otherwise negotiate again with a peer that has moved on, and both
    /// sessions would time out in a loop. Returns whether there was one.
    /// One for a newer room is kept, because the user can join it before this session has
    /// left the last one.
    pub(crate) fn discard_room_reconcile(&self, ended: u64) -> bool {
        self.reconcile_room_generation
            .compare_exchange(ended, 0, Relaxed, Relaxed)
            .is_ok()
    }

    pub(crate) async fn defer_room_predecessor(&self, predecessor: Arc<SessionState>) {
        *self.deferred_room_predecessor.lock().await = Some(predecessor);
    }

    pub(crate) async fn take_deferred_room_predecessor(&self) -> Option<Arc<SessionState>> {
        self.deferred_room_predecessor.lock().await.take()
    }

    pub(crate) async fn complete_room_replacement(&self) {
        if let Some(predecessor) = self.take_deferred_room_predecessor().await {
            predecessor.teardown().await;
        }
    }
}
