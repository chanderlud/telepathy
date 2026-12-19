//! Direct attempts and the inbound candidates that can still publish a session.
use iroh::PublicKey;
use std::collections::HashMap;
use tokio::sync::oneshot;

/// Counts one inbound connection against a peer's direct attempt until
/// dropped. The directory registered a completion when it issued the lease and
/// observes the drop there, without the lease sending anything.
pub(crate) struct IncomingCandidateLease {
    pub(super) _held: oneshot::Sender<()>,
}

/// Per-peer attempt bookkeeping. A call waits for a session only while the
/// peer's current direct attempt, or an inbound candidate handed off from it,
/// can still publish one.
#[derive(Default)]
pub(crate) struct Availability {
    peers: HashMap<PublicKey, PeerAvailability>,
}

#[derive(Default)]
struct PeerAvailability {
    next_attempt_id: u64,
    active_attempt: Option<DirectAttempt>,
}

struct DirectAttempt {
    id: u64,
    direct_completed: bool,
    candidates: usize,
}

/// Whether a transition changed what a waiting call can observe.
#[must_use]
pub(crate) struct Changed(pub(crate) bool);

impl Availability {
    /// Returns the live attempt or starts a new one.
    pub(crate) fn begin_direct_attempt(&mut self, peer: PublicKey) -> (u64, Changed) {
        let state = self.peers.entry(peer).or_default();
        if let Some(attempt) = &state.active_attempt {
            return (attempt.id, Changed(false));
        }
        state.next_attempt_id = state.next_attempt_id.wrapping_add(1);
        let id = state.next_attempt_id;
        state.active_attempt = Some(DirectAttempt {
            id,
            direct_completed: false,
            candidates: 0,
        });
        (id, Changed(true))
    }

    pub(crate) fn is_current_direct_attempt(&self, peer: PublicKey, attempt_id: u64) -> bool {
        self.attempt(peer)
            .is_some_and(|attempt| attempt.id == attempt_id)
    }

    pub(crate) fn is_waiting(&self, peer: PublicKey) -> bool {
        self.attempt(peer).is_some()
    }

    /// The dial for `attempt_id` has finished. The attempt ends once every
    /// inbound candidate handed off from it has resolved too.
    pub(crate) fn complete_direct_attempt(&mut self, peer: PublicKey, attempt_id: u64) -> Changed {
        let Some(state) = self.peers.get_mut(&peer) else {
            return Changed(false);
        };
        let Some(attempt) = state.active_attempt.as_mut().filter(|a| a.id == attempt_id) else {
            return Changed(false);
        };
        attempt.direct_completed = true;
        if attempt.candidates == 0 {
            state.active_attempt = None;
        }
        Changed(true)
    }

    /// Counts an inbound connection from `peer` against its live attempt.
    pub(crate) fn hand_off_incoming_candidate(&mut self, peer: PublicKey) -> Option<u64> {
        let attempt = self.peers.get_mut(&peer)?.active_attempt.as_mut()?;
        attempt.candidates += 1;
        Some(attempt.id)
    }

    pub(crate) fn release_incoming_candidate(
        &mut self,
        peer: PublicKey,
        attempt_id: u64,
    ) -> Changed {
        let Some(state) = self.peers.get_mut(&peer) else {
            return Changed(false);
        };
        let Some(attempt) = state.active_attempt.as_mut().filter(|a| a.id == attempt_id) else {
            return Changed(false);
        };
        attempt.candidates = attempt.candidates.saturating_sub(1);
        if attempt.direct_completed && attempt.candidates == 0 {
            state.active_attempt = None;
        }
        Changed(true)
    }

    /// Ends every attempt. Attempt IDs keep increasing so a late completion
    /// cannot match a later attempt.
    pub(crate) fn terminalize_all(&mut self) -> Changed {
        let mut changed = false;
        for state in self.peers.values_mut() {
            changed |= state.active_attempt.take().is_some();
        }
        Changed(changed)
    }

    /// Ends `peer`'s attempt, keeping its attempt IDs increasing.
    pub(crate) fn terminalize(&mut self, peer: PublicKey) -> Changed {
        Changed(
            self.peers
                .get_mut(&peer)
                .is_some_and(|state| state.active_attempt.take().is_some()),
        )
    }

    fn attempt(&self, peer: PublicKey) -> Option<&DirectAttempt> {
        self.peers.get(&peer)?.active_attempt.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::Availability;
    use iroh::SecretKey;

    #[test]
    fn incoming_candidates_keep_the_direct_attempt_live_until_all_resolve() {
        let mut availability = Availability::default();
        let peer = SecretKey::generate().public();
        let (attempt, _) = availability.begin_direct_attempt(peer);
        let first = availability.hand_off_incoming_candidate(peer).unwrap();
        let second = availability.hand_off_incoming_candidate(peer).unwrap();
        assert_eq!((first, second), (attempt, attempt));

        let _ = availability.complete_direct_attempt(peer, attempt);
        let _ = availability.release_incoming_candidate(peer, first);
        assert!(
            availability.is_current_direct_attempt(peer, attempt),
            "one candidate must preserve the completed direct attempt"
        );
        let _ = availability.release_incoming_candidate(peer, second);
        assert!(
            !availability.is_waiting(peer),
            "the final candidate must end the completed direct attempt"
        );
    }

    #[test]
    fn terminalized_attempt_ids_are_never_reused() {
        let mut availability = Availability::default();
        let peer = SecretKey::generate().public();
        let (stale, _) = availability.begin_direct_attempt(peer);
        assert!(availability.terminalize_all().0);
        assert!(!availability.is_waiting(peer));

        let (fresh, _) = availability.begin_direct_attempt(peer);
        assert_ne!(stale, fresh);
        assert!(!availability.complete_direct_attempt(peer, stale).0);
        assert!(
            availability.is_current_direct_attempt(peer, fresh),
            "a completion from the terminalized attempt must not end its successor"
        );
    }

    #[test]
    fn repeated_begins_coalesce_into_the_live_attempt() {
        let mut availability = Availability::default();
        let peer = SecretKey::generate().public();
        let (first, changed) = availability.begin_direct_attempt(peer);
        assert!(changed.0);
        let (second, changed) = availability.begin_direct_attempt(peer);
        assert_eq!(first, second);
        assert!(!changed.0);
    }
}
