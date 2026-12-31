//! The end of a session, alone, with its contact or in the drain.

use super::SessionRelation;
use super::candidates::{
    PendingSessionCandidateResolution, PendingSessionCandidateResolutionOutcome,
};
use crate::engine::Result;
use crate::engine::call::slot::EndNotice;
use crate::engine::directory::{DirectoryClosed, DirectoryHandle, DirectoryState};
use crate::engine::session::SessionState;
use iroh::PublicKey;
use std::sync::Arc;
use uuid::Uuid;

/// One step of retiring a finished session.
pub(crate) enum Retirement {
    /// A deferred candidate behind this session has not resolved yet.
    WaitForCandidate(PendingSessionCandidateResolution),
    Done {
        still_current: bool,
    },
}

impl DirectoryHandle {
    pub(crate) async fn retire(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        awaited: Option<Uuid>,
        notice: EndNotice,
    ) -> Result<Retirement> {
        self.turn(move |state| state.retire(peer, session_id, awaited, notice))
            .await
            .unwrap_or(Ok(Retirement::Done {
                still_current: false,
            }))
    }

    pub(crate) async fn stop_peer(&self, peer: PublicKey) -> Option<Arc<SessionState>> {
        self.turn(move |state| state.stop_peer(peer))
            .await
            .unwrap_or_default()
    }

    /// Runs `announce_stopped` and drains the directory in one turn. Connection statuses
    /// are emitted in turns too, so none can follow the announcement.
    pub(crate) async fn drain(
        &self,
        announce_stopped: impl Fn() + Clone + Send + 'static,
    ) -> Vec<Arc<SessionState>> {
        let in_turn = announce_stopped.clone();
        let drained = self
            .turn(move |state| {
                in_turn();
                state.drain()
            })
            .await;
        drained.unwrap_or_else(|DirectoryClosed| {
            // No turn ran, so no session of this directory can report either.
            announce_stopped();
            Vec::new()
        })
    }
}

impl DirectoryState {
    /// Retires a finished session. The caller waits for an unresolved candidate behind it
    /// and retries with that resolution's ID. A session that is still current owns its
    /// connection, which the caller closes. An outgoing call that no session can place
    /// any more ends with `notice`.
    pub(crate) fn retire(
        &mut self,
        peer: PublicKey,
        session_id: Uuid,
        awaited: Option<Uuid>,
        notice: EndNotice,
    ) -> Result<Retirement> {
        if self.relation(peer, session_id) != SessionRelation::Current {
            return Ok(Retirement::Done {
                still_current: false,
            });
        }
        let mut aborted_with_terminal = false;
        let unresolved = match awaited {
            None => self.candidates.resolution_for(peer, session_id),
            Some(resolution) => {
                match self
                    .candidates
                    .resolve_completed(peer, session_id, resolution)
                {
                    PendingSessionCandidateResolutionOutcome::Final {
                        aborted_with_terminal: aborted,
                    } => {
                        aborted_with_terminal = aborted;
                        None
                    }
                    PendingSessionCandidateResolutionOutcome::Superseded(next) => Some(next),
                }
            }
        };
        if let Some(resolution) = unresolved {
            return Ok(Retirement::WaitForCandidate(resolution));
        }

        // Only this session's negotiation could still place the user's own call. An offer that
        // rings waits for the caller's next session, unless the candidate gave up.
        self.call_slot.end_own_call(peer, notice);
        if aborted_with_terminal {
            self.call_slot.end_ringing(peer, None);
        }
        self.sessions.remove(&peer);
        // A start may be waiting for this session to go.
        self.changed(true);
        self.audio.reset_peer_output_volume(&peer)?;
        Ok(Retirement::Done {
            still_current: true,
        })
    }

    /// Ends everything of a deleted contact in one turn. The caller finishes the returned
    /// session's asynchronous teardown.
    pub(crate) fn stop_peer(&mut self, peer: PublicKey) -> Option<Arc<SessionState>> {
        let removed = self.sessions.remove(&peer);
        self.call_slot.abandon(Some(peer));
        self.candidates.cancel_peer(peer);
        self.withdrawn.clear_peer(peer);
        self.incoming_offers.clear_peer(peer);
        let changed = self.availability.terminalize(peer);
        self.changed(removed.is_some() || changed.0);
        removed
    }

    /// Detaches and signals every session, and ends whatever waits on one. An active
    /// call, a room, an audio test and an identity switch keep the slot. The caller
    /// finishes each returned session's asynchronous teardown.
    pub(crate) fn drain(&mut self) -> Vec<Arc<SessionState>> {
        self.draining = true;
        let sessions: Vec<_> = self.sessions.drain().map(|(_, session)| session).collect();
        // Before the stop, or a session could tell its peer that the call goes on elsewhere.
        self.call_slot.abandon(None);
        for session in &sessions {
            session.stop_session.cancel();
        }
        self.candidates.cancel_all();
        self.incoming_offers.clear_all();
        self.outbound.clear();
        let changed = self.availability.terminalize_all();
        self.changed(changed.0 || !sessions.is_empty());
        sessions
    }
}
