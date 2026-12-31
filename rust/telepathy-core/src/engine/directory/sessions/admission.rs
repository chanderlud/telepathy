//! The publication of a session for its peer.

use super::SessionRelation;
use super::candidates::PendingSessionCandidateLease;
use crate::engine::directory::{DirectoryHandle, DirectoryState};
use crate::engine::session::SessionState;
use iroh::PublicKey;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// Result of offering a new connection's session to the directory.
pub(crate) enum Admission {
    /// The iteration stopped; the connection must close unpublished.
    Stopped,
    /// The session is current. A displaced predecessor, if any, is returned
    /// for the caller to signal after publication.
    Published {
        predecessor: Option<Arc<SessionState>>,
    },
    /// The live predecessor keeps the peer; the new connection waits behind it.
    Deferred {
        predecessor: Arc<SessionState>,
        candidate: PendingSessionCandidateLease,
    },
}

impl DirectoryHandle {
    pub(crate) async fn admit(
        &self,
        peer: PublicKey,
        session: Arc<SessionState>,
        keep_new: bool,
        scopes: [CancellationToken; 3],
    ) -> Admission {
        self.turn(move |state| {
            let stopped = scopes.iter().any(CancellationToken::is_cancelled);
            state.admit(peer, &session, keep_new, stopped)
        })
        .await
        .unwrap_or(Admission::Stopped)
    }

    pub(crate) async fn promote(
        &self,
        peer: PublicKey,
        session: Arc<SessionState>,
        predecessor: Uuid,
        candidate: Uuid,
    ) -> bool {
        self.turn(move |state| state.promote(peer, &session, predecessor, candidate))
            .await
            .unwrap_or(false)
    }

    pub(crate) async fn restore_room_predecessor(
        &self,
        peer: PublicKey,
        replacement: Uuid,
        predecessor: Arc<SessionState>,
    ) -> bool {
        self.turn(move |state| state.restore_room_predecessor(peer, replacement, &predecessor))
            .await
            .unwrap_or(false)
    }
}

impl DirectoryState {
    /// Publishes `session` or defers it behind the live predecessor. The lower
    /// public key keeps its client connection (`keep_new`).
    pub(crate) fn admit(
        &mut self,
        peer: PublicKey,
        session: &Arc<SessionState>,
        keep_new: bool,
        stopped: bool,
    ) -> Admission {
        if stopped || !self.is_accepting() {
            return Admission::Stopped;
        }
        let Some(predecessor) = self.sessions.get(&peer).cloned() else {
            self.publish(peer, session);
            return Admission::Published { predecessor: None };
        };
        if keep_new {
            self.publish(peer, session);
            Admission::Published {
                predecessor: Some(predecessor),
            }
        } else {
            let candidate = self.candidates.install(peer, predecessor.id);
            // A pending outgoing call may be waiting for this candidate.
            self.changed(true);
            Admission::Deferred {
                predecessor,
                candidate,
            }
        }
    }

    fn publish(&mut self, peer: PublicKey, session: &Arc<SessionState>) {
        // The frontend last heard of the peer from another session, or not at all.
        session.mark_status_unreported();
        self.sessions.insert(peer, Arc::clone(session));
        self.changed(true);
    }

    /// Promotes a deferred candidate once its predecessor has finished, unless
    /// the candidate was cancelled or another session replaced the predecessor.
    pub(crate) fn promote(
        &mut self,
        peer: PublicKey,
        session: &Arc<SessionState>,
        predecessor: Uuid,
        candidate: Uuid,
    ) -> bool {
        if self.candidates.is_cancelled(peer, candidate)
            || self.relation(peer, predecessor) != SessionRelation::Current
        {
            return false;
        }
        self.publish(peer, session);
        self.candidates.promote(peer, candidate);
        true
    }

    /// Restores a room predecessor after its replacement aborted admission, if it is
    /// still viable and the replacement still owns the entry.
    pub(crate) fn restore_room_predecessor(
        &mut self,
        peer: PublicKey,
        replacement: Uuid,
        predecessor: &Arc<SessionState>,
    ) -> bool {
        if predecessor.can_restore_room_predecessor()
            && self.relation(peer, replacement) == SessionRelation::Current
        {
            self.publish(peer, predecessor);
            true
        } else {
            false
        }
    }
}
