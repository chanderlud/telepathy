//! Connections from a peer that wait behind its live session. A candidate may read ahead,
//! but it negotiates only after promotion.

use iroh::PublicKey;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex as StdMutex};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Clone, Default)]
pub(crate) struct PendingSessionCandidateRegistry {
    inner: Arc<StdMutex<HashMap<PublicKey, PendingSessionCandidate>>>,
}

impl PendingSessionCandidateRegistry {
    /// Parks a connection behind the session `_predecessor_id`. It always gets a place: an
    /// older candidate for the peer gives way to it.
    pub(crate) fn install(
        &self,
        peer: PublicKey,
        predecessor_id: Uuid,
    ) -> PendingSessionCandidateLease {
        let mut candidates = self.inner.lock().unwrap();
        let terminal_pending = if let Some(candidate) = candidates.remove(&peer) {
            // The newest connection wins. A peer dials only while it has no session, so
            // the parked connection belongs to a previous run of that peer. Completing
            // its resolution lets a waiting predecessor look again and find this
            // replacement.
            candidate.cancellation.cancel();
            candidate.resolution.completion.cancel();
            candidate.predecessor_id == predecessor_id
                && candidate.resolution.terminal_pending.load(Relaxed)
        } else {
            false
        };
        let id = Uuid::new_v4();
        let cancellation = CancellationToken::new();
        let resolution = PendingSessionCandidateResolution {
            id,
            completion: CancellationToken::new(),
            promoted: Arc::new(AtomicBool::new(false)),
            terminal_pending: Arc::new(AtomicBool::new(terminal_pending)),
        };
        candidates.insert(
            peer,
            PendingSessionCandidate {
                id,
                predecessor_id,
                cancellation: cancellation.clone(),
                resolution: resolution.clone(),
            },
        );
        PendingSessionCandidateLease {
            registry: self.clone(),
            peer,
            id,
            cancellation,
            resolution,
        }
    }

    pub(crate) fn resolution_for(
        &self,
        peer: PublicKey,
        predecessor_id: Uuid,
    ) -> Option<PendingSessionCandidateResolution> {
        self.inner.lock().unwrap().get(&peer).and_then(|candidate| {
            (candidate.predecessor_id == predecessor_id).then(|| candidate.resolution.clone())
        })
    }

    pub(crate) fn claim_terminal_resolution(
        &self,
        peer: PublicKey,
        predecessor_id: Uuid,
    ) -> Option<PendingSessionCandidateResolution> {
        let candidates = self.inner.lock().unwrap();
        let candidate = candidates.get(&peer)?;
        if candidate.predecessor_id != predecessor_id {
            return None;
        }
        candidate.resolution.terminal_pending.store(true, Relaxed);
        Some(candidate.resolution.clone())
    }

    pub(crate) fn resolve_completed(
        &self,
        peer: PublicKey,
        predecessor_id: Uuid,
        resolution_id: Uuid,
    ) -> PendingSessionCandidateResolutionOutcome {
        let mut candidates = self.inner.lock().unwrap();
        let Some(candidate) = candidates.get(&peer) else {
            return PendingSessionCandidateResolutionOutcome::Final {
                aborted_with_terminal: false,
            };
        };
        if candidate.id == resolution_id {
            let aborted_with_terminal = candidate.resolution.aborted_with_terminal();
            candidates.remove(&peer);
            PendingSessionCandidateResolutionOutcome::Final {
                aborted_with_terminal,
            }
        } else if candidate.predecessor_id == predecessor_id {
            PendingSessionCandidateResolutionOutcome::Superseded(candidate.resolution.clone())
        } else {
            PendingSessionCandidateResolutionOutcome::Final {
                aborted_with_terminal: false,
            }
        }
    }

    /// Cancels every candidate and completes its resolution, so that a waiting
    /// predecessor wakes without the lease being dropped. A failed directory calls this
    /// while unwinding, so it tolerates poisoning.
    pub(crate) fn cancel_all(&self) {
        let candidates = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for candidate in candidates.values() {
            candidate.cancellation.cancel();
            candidate.resolution.completion.cancel();
        }
    }

    /// A candidate counts as cancelled once its own token is cancelled or a
    /// newer connection superseded it.
    pub(crate) fn is_cancelled(&self, peer: PublicKey, id: Uuid) -> bool {
        self.inner
            .lock()
            .unwrap()
            .get(&peer)
            .is_none_or(|candidate| candidate.id != id || candidate.cancellation.is_cancelled())
    }

    /// Cancels `peer`'s candidate and completes its resolution, as
    /// [`Self::cancel_all`] does for every peer.
    pub(crate) fn cancel_peer(&self, peer: PublicKey) {
        if let Some(candidate) = self.inner.lock().unwrap().get(&peer) {
            candidate.cancellation.cancel();
            candidate.resolution.completion.cancel();
        }
    }

    pub(crate) fn promote(&self, peer: PublicKey, id: Uuid) {
        let mut candidates = self.inner.lock().unwrap();
        if let Some(candidate) = candidates.get(&peer).filter(|candidate| candidate.id == id) {
            candidate.resolution.promoted.store(true, Relaxed);
            candidate.resolution.completion.cancel();
            candidates.remove(&peer);
        }
    }
}

pub(crate) struct PendingSessionCandidate {
    id: Uuid,
    predecessor_id: Uuid,
    cancellation: CancellationToken,
    resolution: PendingSessionCandidateResolution,
}

#[derive(Clone)]
pub(crate) struct PendingSessionCandidateResolution {
    id: Uuid,
    completion: CancellationToken,
    promoted: Arc<AtomicBool>,
    terminal_pending: Arc<AtomicBool>,
}

impl PendingSessionCandidateResolution {
    pub(crate) fn id(&self) -> Uuid {
        self.id
    }

    pub(crate) async fn completed(&self) {
        self.completion.cancelled().await;
    }

    pub(crate) fn aborted(&self) -> bool {
        self.completion.is_cancelled() && !self.promoted.load(Relaxed)
    }

    pub(crate) fn aborted_with_terminal(&self) -> bool {
        self.aborted() && self.terminal_pending.load(Relaxed)
    }
}

pub(crate) enum PendingSessionCandidateResolutionOutcome {
    Final { aborted_with_terminal: bool },
    Superseded(PendingSessionCandidateResolution),
}

pub(crate) struct PendingSessionCandidateLease {
    registry: PendingSessionCandidateRegistry,
    peer: PublicKey,
    id: Uuid,
    cancellation: CancellationToken,
    resolution: PendingSessionCandidateResolution,
}

impl PendingSessionCandidateLease {
    pub(crate) async fn cancelled(&self) {
        self.cancellation.cancelled().await;
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancellation.is_cancelled()
    }

    pub(crate) fn id(&self) -> Uuid {
        self.id
    }
}

impl Drop for PendingSessionCandidateLease {
    fn drop(&mut self) {
        let mut candidates = self.registry.inner.lock().unwrap();
        if candidates
            .get(&self.peer)
            .is_some_and(|candidate| candidate.id == self.id)
        {
            if !self.resolution.terminal_pending.load(Relaxed) {
                candidates.remove(&self.peer);
            }
            self.resolution.completion.cancel();
        }
    }
}

#[cfg(test)]
mod tests;
