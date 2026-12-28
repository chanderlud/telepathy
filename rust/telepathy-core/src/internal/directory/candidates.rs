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
mod tests {
    use super::*;
    use iroh::SecretKey;

    #[tokio::test]
    async fn pending_session_candidates_are_bounded_and_cancel_to_completion() {
        let registry = PendingSessionCandidateRegistry::default();
        let peer = SecretKey::generate().public();
        let predecessor_id = Uuid::new_v4();
        let first = registry.install(peer, predecessor_id);
        let first_resolution = registry
            .resolution_for(peer, predecessor_id)
            .expect("the predecessor should observe the first candidate");
        let second = registry.install(peer, predecessor_id);
        assert!(
            first.is_cancelled(),
            "the superseded candidate must be cancelled so its connection closes"
        );
        first_resolution.completed().await;
        let PendingSessionCandidateResolutionOutcome::Superseded(current) =
            registry.resolve_completed(peer, predecessor_id, first_resolution.id)
        else {
            panic!("predecessor waiters must follow the replacement candidate");
        };
        drop(first);
        assert_eq!(
            registry
                .resolution_for(peer, predecessor_id)
                .map(|resolution| resolution.id),
            Some(current.id),
            "dropping the superseded lease must keep the replacement registered"
        );
        let completion = registry
            .resolution_for(peer, predecessor_id)
            .expect("the predecessor should observe candidate completion");

        registry.cancel_all();
        assert!(
            second.is_cancelled(),
            "reset must cancel the retained candidate"
        );
        drop(second);
        completion.completed().await;

        assert!(
            !registry.install(peer, predecessor_id).is_cancelled(),
            "candidate ownership must be reusable after cancellation completes"
        );
    }

    #[tokio::test]
    async fn canceled_pending_candidate_registry_entry_survives_lease_completion() {
        let registry = PendingSessionCandidateRegistry::default();
        let peer = SecretKey::generate().public();
        let predecessor_id = Uuid::new_v4();
        let lease = registry.install(peer, predecessor_id);
        let resolution = registry
            .resolution_for(peer, predecessor_id)
            .expect("the predecessor should observe candidate completion");

        registry.cancel_all();
        assert!(
            lease.is_cancelled(),
            "reset must cancel the retained candidate"
        );
        drop(lease);
        resolution.completed().await;

        assert!(
            registry.resolution_for(peer, predecessor_id).is_none(),
            "lease completion must remove the canceled candidate registry entry"
        );
    }

    #[tokio::test]
    async fn terminal_resolution_survives_sequential_aborted_candidates() {
        let registry = PendingSessionCandidateRegistry::default();
        let peer = SecretKey::generate().public();
        let predecessor_id = Uuid::new_v4();
        let first = registry.install(peer, predecessor_id);
        let first_resolution = registry
            .claim_terminal_resolution(peer, predecessor_id)
            .expect("the predecessor should defer its terminal outcome");

        drop(first);
        first_resolution.completed().await;

        let second = registry.install(peer, predecessor_id);
        let second_resolution = registry
            .resolution_for(peer, predecessor_id)
            .expect("the replacement candidate should inherit predecessor resolution");
        let PendingSessionCandidateResolutionOutcome::Superseded(observed_second) =
            registry.resolve_completed(peer, predecessor_id, first_resolution.id)
        else {
            panic!("the stale first resolution must defer to the current candidate");
        };
        assert_eq!(observed_second.id, second_resolution.id);

        drop(second);
        second_resolution.completed().await;

        assert!(matches!(
            registry.resolve_completed(peer, predecessor_id, second_resolution.id),
            PendingSessionCandidateResolutionOutcome::Final {
                aborted_with_terminal: true
            }
        ));
    }

    /// A candidate that owes a call's end closes the peer's ringing call when it gives up.
    #[test]
    fn a_newer_candidate_owes_an_end_only_if_the_same_session_left_a_call_to_the_older() {
        let registry = PendingSessionCandidateRegistry::default();
        let peer = SecretKey::generate().public();
        let (predecessor, other) = (Uuid::new_v4(), Uuid::new_v4());
        let owes_an_end = |behind| {
            let newer = registry.install(peer, behind);
            let resolution = registry.resolution_for(peer, behind).unwrap();
            drop(newer);
            resolution.aborted_with_terminal()
        };

        let _older = registry.install(peer, predecessor);
        assert!(!owes_an_end(predecessor), "no call was left to the older");

        let _older = registry.install(peer, predecessor);
        registry
            .claim_terminal_resolution(peer, predecessor)
            .unwrap();
        assert!(!owes_an_end(other), "the call belongs to another session");
    }

    #[tokio::test]
    async fn stale_aborted_resolution_waits_for_viable_successor() {
        let registry = PendingSessionCandidateRegistry::default();
        let peer = SecretKey::generate().public();
        let predecessor_id = Uuid::new_v4();
        let first = registry.install(peer, predecessor_id);
        let first_resolution = registry
            .claim_terminal_resolution(peer, predecessor_id)
            .expect("the predecessor should defer its terminal outcome");

        drop(first);
        first_resolution.completed().await;

        let second = registry.install(peer, predecessor_id);
        let second_resolution = registry
            .resolution_for(peer, predecessor_id)
            .expect("the predecessor should observe the viable successor");
        let PendingSessionCandidateResolutionOutcome::Superseded(observed_second) =
            registry.resolve_completed(peer, predecessor_id, first_resolution.id)
        else {
            panic!("stale completion must not resolve while a successor remains viable");
        };
        assert_eq!(observed_second.id, second_resolution.id);

        registry.promote(peer, second.id());
        observed_second.completed().await;

        assert!(matches!(
            registry.resolve_completed(peer, predecessor_id, observed_second.id),
            PendingSessionCandidateResolutionOutcome::Final {
                aborted_with_terminal: false
            }
        ));
    }

    #[tokio::test]
    async fn promoted_candidate_does_not_inherit_abort_outcome() {
        let registry = PendingSessionCandidateRegistry::default();
        let peer = SecretKey::generate().public();
        let predecessor_id = Uuid::new_v4();
        let candidate = registry.install(peer, predecessor_id);
        let resolution = registry
            .claim_terminal_resolution(peer, predecessor_id)
            .expect("the predecessor should defer its terminal outcome");

        registry.promote(peer, candidate.id());
        resolution.completed().await;

        assert!(
            !resolution.aborted_with_terminal(),
            "promotion must preserve the pending call instead of terminalizing it"
        );
        assert!(
            registry.resolution_for(peer, predecessor_id).is_none(),
            "promotion must remove the resolved candidate"
        );
    }
}
