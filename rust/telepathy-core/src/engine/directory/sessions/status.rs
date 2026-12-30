//! What the frontend hears about the connection to a peer. A closed directory reports every
//! status stale.

use crate::engine::directory::{DirectoryHandle, DirectoryState};
use crate::engine::frontend_events::{FrontendEvents, Observation};
use crate::types::SessionStatus;
use iroh::PublicKey;
use tokio::sync::oneshot;
use uuid::Uuid;

/// Whether a session status may reach the frontend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StatusDecision {
    Emit,
    Stale,
    SuppressedActiveSession,
}

impl DirectoryHandle {
    /// See [`DirectoryState::report_session_again`]. A closed directory has no session.
    pub(crate) async fn report_session_again(&self, peer: PublicKey) -> bool {
        self.turn(move |state| state.report_session_again(peer))
            .await
            .unwrap_or(false)
    }

    pub(crate) async fn begin_outbound_attempt(&self, peer: PublicKey) -> u64 {
        self.turn(move |state| state.begin_outbound_attempt(peer))
            .await
            .unwrap_or(0)
    }

    pub(crate) async fn outbound_generation(&self, peer: PublicKey) -> u64 {
        self.turn(move |state| state.outbound_generation(peer))
            .await
            .unwrap_or(0)
    }

    /// Decides whether the frontend hears `status` and emits it in the same turn, which
    /// orders it against the drain's `Stopped` and a session's own status. With `wait`,
    /// the returned receiver resolves once the frontend has answered.
    pub(crate) async fn emit_outbound_status(
        &self,
        peer: PublicKey,
        generation: u64,
        status: SessionStatus,
        events: FrontendEvents,
        wait: bool,
    ) -> (StatusDecision, Option<oneshot::Receiver<()>>) {
        self.turn(move |state| {
            let inactive = matches!(status, SessionStatus::Inactive);
            let decision = state.outbound_status(peer, generation, inactive);
            if decision != StatusDecision::Emit {
                return (decision, None);
            }
            state.status_told(peer);
            if wait {
                let answered = events.emit_and_wait(Observation::Session(status, peer));
                (decision, Some(answered))
            } else {
                events.session_status(status, peer);
                (decision, None)
            }
        })
        .await
        .unwrap_or((StatusDecision::Stale, None))
    }

    /// Decides whether the frontend hears `Inactive` for a retired session and emits it
    /// in the same turn.
    pub(crate) async fn emit_inactive(
        &self,
        peer: PublicKey,
        session_generation: u64,
        events: FrontendEvents,
    ) -> StatusDecision {
        self.turn(move |state| {
            let decision = state.inactive_status(peer, session_generation);
            if decision == StatusDecision::Emit {
                events.session_status(SessionStatus::Inactive, peer);
            }
            decision
        })
        .await
        .unwrap_or(StatusDecision::Stale)
    }

    /// Tells the frontend where `session_id`'s connection runs, if that is the peer's
    /// current session. Deciding and emitting in one turn orders the status before the
    /// drain's `Stopped` and before whatever follows the session's retirement.
    pub(crate) async fn report_connected(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        status: SessionStatus,
        events: FrontendEvents,
    ) {
        _ = self
            .turn(move |state| {
                if state.take_status_report(peer, session_id) {
                    events.session_status(status, peer);
                }
            })
            .await;
    }
}

impl DirectoryState {
    /// Whether `session_id` is the session whose connection the frontend should show
    /// for `peer`: the current one, still running, in a directory that has not drained.
    pub(crate) fn reports_status(&self, peer: PublicKey, session_id: Uuid) -> bool {
        self.is_accepting()
            && self
                .sessions
                .get(&peer)
                .is_some_and(|session| session.id == session_id && !session.is_finished())
    }

    /// [`Self::reports_status`], and records that the frontend is told this session's
    /// path in this turn.
    pub(crate) fn take_status_report(&self, peer: PublicKey, session_id: Uuid) -> bool {
        let reports = self.reports_status(peer, session_id);
        if reports && let Some(session) = self.sessions.get(&peer) {
            session.mark_status_reported();
        }
        reports
    }

    /// The frontend is told another status for `peer` in this turn, which replaces what
    /// it showed for the peer's session. That session reports its path again.
    pub(crate) fn status_told(&self, peer: PublicKey) {
        _ = self.report_session_again(peer);
    }

    /// Whether `peer` has a session. If so it reports its connection again at its next
    /// sample, which answers a request to connect to a contact that is already connected.
    pub(crate) fn report_session_again(&self, peer: PublicKey) -> bool {
        let session = self.sessions.get(&peer);
        if let Some(session) = session {
            session.mark_status_unreported();
        }
        session.is_some()
    }

    pub(crate) fn begin_outbound_attempt(&mut self, peer: PublicKey) -> u64 {
        let generation = self.outbound.entry(peer).or_insert(0);
        *generation += 1;
        *generation
    }

    pub(crate) fn outbound_generation(&self, peer: PublicKey) -> u64 {
        self.outbound.get(&peer).copied().unwrap_or(0)
    }

    pub(crate) fn outbound_status(
        &self,
        peer: PublicKey,
        generation: u64,
        inactive: bool,
    ) -> StatusDecision {
        if self.outbound.get(&peer) != Some(&generation) {
            StatusDecision::Stale
        } else if inactive && self.sessions.contains_key(&peer) {
            StatusDecision::SuppressedActiveSession
        } else {
            StatusDecision::Emit
        }
    }

    pub(crate) fn inactive_status(
        &self,
        peer: PublicKey,
        session_generation: u64,
    ) -> StatusDecision {
        if self.outbound_generation(peer) > session_generation {
            StatusDecision::Stale
        } else if self.sessions.contains_key(&peer) {
            StatusDecision::SuppressedActiveSession
        } else {
            StatusDecision::Emit
        }
    }
}
