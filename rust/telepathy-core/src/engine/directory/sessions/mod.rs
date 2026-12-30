//! The current session of each peer. A closed directory has none, and a session handle never
//! authorizes a later write.
mod admission;
pub(in crate::engine::directory) mod candidates;
pub(crate) mod collision;
mod retirement;
mod status;

pub(crate) use admission::Admission;
pub(crate) use retirement::Retirement;
pub(crate) use status::StatusDecision;

use super::{DirectoryHandle, DirectoryState};
use crate::engine::session::SessionState;
use iroh::PublicKey;
use std::sync::Arc;
use tokio::sync::watch;
use uuid::Uuid;

/// How a session relates to the current entry for its peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionRelation {
    Current,
    Absent,
    Replaced,
}

/// How a pending outgoing call that lost its session can continue.
#[derive(Debug)]
pub(crate) enum Replacement {
    /// Another session took the peer's entry and re-drives the call.
    Replaced,
    /// A deferred candidate waits behind the session. It re-drives the call once it is
    /// promoted.
    Candidate,
    /// Neither yet. The receiver was subscribed in the turn that decided, so a session
    /// or candidate that arrives afterwards always wakes it.
    Wait(watch::Receiver<u64>),
}

impl DirectoryHandle {
    pub(crate) async fn session(&self, peer: &PublicKey) -> Option<Arc<SessionState>> {
        let peer = *peer;
        self.turn(move |state| state.session(&peer))
            .await
            .ok()
            .flatten()
    }

    pub(crate) async fn relation(&self, peer: PublicKey, session_id: Uuid) -> SessionRelation {
        self.turn(move |state| state.relation(peer, session_id))
            .await
            .unwrap_or(SessionRelation::Absent)
    }

    pub(crate) async fn is_current(&self, peer: PublicKey, session_id: Uuid) -> bool {
        self.relation(peer, session_id).await == SessionRelation::Current
    }

    pub(crate) async fn sessions(&self) -> Vec<(PublicKey, Arc<SessionState>)> {
        self.turn(|state| state.sessions())
            .await
            .unwrap_or_default()
    }

    pub(crate) async fn notify_members(&self, members: Vec<PublicKey>, generation: u64) {
        _ = self
            .turn(move |state| state.notify_members(&members, generation))
            .await;
    }

    /// See [`DirectoryState::replacement_for`]. A closed directory has no replacement
    /// and nothing to wait for.
    pub(crate) async fn replacement_for(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        claim_terminal: bool,
    ) -> Option<Replacement> {
        self.turn(move |state| state.replacement_for(peer, session_id, claim_terminal))
            .await
            .ok()
    }
}

impl DirectoryState {
    pub(crate) fn session(&self, peer: &PublicKey) -> Option<Arc<SessionState>> {
        self.sessions.get(peer).cloned()
    }

    pub(crate) fn relation(&self, peer: PublicKey, session_id: Uuid) -> SessionRelation {
        match self.sessions.get(&peer) {
            Some(session) if session.id == session_id => SessionRelation::Current,
            Some(_) => SessionRelation::Replaced,
            None => SessionRelation::Absent,
        }
    }

    pub(crate) fn sessions(&self) -> Vec<(PublicKey, Arc<SessionState>)> {
        self.sessions
            .iter()
            .map(|(peer, session)| (*peer, Arc::clone(session)))
            .collect()
    }

    pub(crate) fn notify_members(&self, members: &[PublicKey], generation: u64) {
        for member in members {
            if let Some(session) = self.sessions.get(member) {
                session.notify_room_reconcile(generation);
            }
        }
    }

    /// Looks for what replaces `session_id` for a pending outgoing call. With
    /// `claim_terminal`, a candidate found here also takes on the call's end if it
    /// aborts, so the caller can leave the call to it.
    pub(crate) fn replacement_for(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        claim_terminal: bool,
    ) -> Replacement {
        if self.relation(peer, session_id) == SessionRelation::Replaced {
            return Replacement::Replaced;
        }
        let candidate = if claim_terminal {
            self.candidates.claim_terminal_resolution(peer, session_id)
        } else {
            self.candidates.resolution_for(peer, session_id)
        };
        match candidate {
            Some(_) => Replacement::Candidate,
            None => Replacement::Wait(self.changes.subscribe()),
        }
    }
}
