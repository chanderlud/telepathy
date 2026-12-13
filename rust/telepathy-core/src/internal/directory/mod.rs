pub(crate) mod collision;

use crate::internal::Result;
use crate::internal::call::slot::{CallSlot, OutgoingSlotDecision, PendingDirectCallSlot};
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::runtime::TelepathyCore;
use crate::internal::session::SessionState;
use crate::types::SessionStatus;
use iroh::PublicKey;
use std::collections::HashMap;
use std::sync::Arc;
use telepathy_audio::devices::AudioHost;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};
use uuid::Uuid;

/// The room can signal the current sessions and validate a joining transport.
/// Neither operation exposes a session handle or keeps the lock across I/O.
#[derive(Clone)]
pub(crate) struct RoomSessions(Arc<RwLock<HashMap<PublicKey, Arc<SessionState>>>>);

impl RoomSessions {
    pub(crate) async fn notify_members(&self, members: &[PublicKey], generation: u64) {
        let sessions = self.0.read().await;
        for member in members {
            if let Some(session) = sessions.get(member) {
                session.notify_room_reconcile(generation);
            }
        }
    }

    pub(crate) async fn is_current(&self, peer: PublicKey, id: Uuid) -> bool {
        match self.0.read().await.get(&peer) {
            Some(session) if session.id == id => return true,
            Some(_) => warn!(event = "room_join_stale_session", peer.id = %peer),
            None => warn!(event = "room_join_missing_session", peer.id = %peer),
        }
        false
    }
}

impl<C, H> TelepathyCore<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(crate) fn room_sessions(&self) -> RoomSessions {
        RoomSessions(Arc::clone(&self.session_states))
    }

    /// The current session with `peer`. The handle observes that session;
    /// it never authorizes a change to the directory.
    pub async fn session(&self, peer: &PublicKey) -> Option<Arc<SessionState>> {
        self.session_states.read().await.get(peer).cloned()
    }

    /// The UUID of the current session with `peer`.
    pub async fn session_id(&self, peer: &PublicKey) -> Option<Uuid> {
        self.session_states
            .read()
            .await
            .get(peer)
            .map(|session| session.id)
    }

    /// Inserts a new outbound attempt
    pub(crate) async fn begin_outbound_attempt(&self, peer: PublicKey) -> u64 {
        let mut attempts = self.outbound_attempts.write().await;
        let generation = attempts.get(&peer).map(|current| current + 1).unwrap_or(1);
        attempts.insert(peer, generation);
        generation
    }

    /// Returns the current outbound generation
    pub(crate) async fn get_outbound_generation(&self, peer: PublicKey) -> u64 {
        self.outbound_attempts
            .read()
            .await
            .get(&peer)
            .copied()
            .unwrap_or(0)
    }

    /// Emits the session status for outbound connections, checks for staleness
    pub(crate) async fn emit_outbound_status(
        &self,
        peer: PublicKey,
        generation: u64,
        status: SessionStatus,
    ) {
        let is_current_outbound_attempt = self
            .outbound_attempts
            .read()
            .await
            .get(&peer)
            .is_some_and(|current| *current == generation);

        if !is_current_outbound_attempt {
            debug!(
                event = "outbound_session_status_stale",
                peer.id = %peer,
                generation,
                ?status
            );
            return;
        }

        if matches!(status, SessionStatus::Inactive)
            && self.session_states.read().await.contains_key(&peer)
        {
            debug!(
                event = "outbound_session_status_suppressed_active_session",
                peer.id = %peer,
                generation
            );
            return;
        }

        self.callbacks.session_status(status, peer).await;
    }

    /// Emits the inactive session status, checking for newer sessions and staleness
    pub(crate) async fn emit_inactive(&self, peer: PublicKey, session_generation: u64) {
        let has_newer_outbound_attempt = self
            .outbound_attempts
            .read()
            .await
            .get(&peer)
            .copied()
            .unwrap_or(0)
            > session_generation;

        if has_newer_outbound_attempt {
            debug!(
                event = "session_inactive_stale_outbound_attempt",
                peer.id = %peer,
                session_generation
            );
            return;
        }

        if self.session_states.read().await.contains_key(&peer) {
            debug!(
                event = "session_inactive_suppressed_active_session",
                peer.id = %peer,
                session_generation
            );
            return;
        }

        self.callbacks
            .session_status(SessionStatus::Inactive, peer)
            .await;
    }

    /// Ends all sessions & restores session_states to default
    pub(crate) async fn reset_sessions(&self) {
        // Drain `session_states` under the write lock so no session task can
        // re-acquire a pending direct-call slot for a peer whose session is no
        // longer the current map entry.
        let sessions: Vec<_> = {
            let mut states = self.session_states.write().await;
            states.drain().map(|(_, session)| session).collect()
        };

        self.cancel_pending_session_candidates();

        for session in &sessions {
            session.teardown().await;
        }

        // Terminal barrier: re-acquire the write lock so any session task that
        // raced past the drain observed an empty map and abandoned its acquisition.
        // Only then can the pending slot be cleared atomically — `Idle`/`ActiveDirect`/
        // `RoomCall`/`AudioTest` are left untouched. The barrier is a secondary
        // defense; the primary one is the `stop_session.is_cancelled()` check at the
        // entry of `negotiate_outgoing_call` and `negotiate_incoming_call`.
        {
            let _states = self.session_states.write().await;
            if let Err(error) = self.core_state.call_slot.clear_pending_direct() {
                warn!(
                    event = "reset_sessions_pending_clear_failed",
                    error = %error
                );
            }
        }

        self.outbound_attempts.write().await.clear();
        self.clear_session_availability();
    }

    /// Atomically validates a direct-call session and acquires its outgoing slot.
    pub(crate) async fn acquire_outgoing_call_slot<'a>(
        &self,
        call_slot: &'a CallSlot,
        peer: PublicKey,
        session_id: Uuid,
        stop_session: &CancellationToken,
    ) -> Result<OutgoingSlotDecision<'a>> {
        // Keep session-map read lock through synchronous slot acquisition.
        // `reset_sessions` needs map write lock before terminal slot clearing, so
        // it drains this session before validation or clears after acquisition.
        // No await occurs while either lock is held.
        let states = self.session_states.read().await;
        if stop_session.is_cancelled() {
            return Ok(OutgoingSlotDecision::SessionStopped);
        }
        if states.get(&peer).is_none_or(|state| state.id != session_id) {
            return Ok(OutgoingSlotDecision::StaleSession);
        }

        match PendingDirectCallSlot::try_acquire_outgoing(call_slot, peer)? {
            Some(slot) => Ok(OutgoingSlotDecision::Acquired(slot)),
            None => Ok(OutgoingSlotDecision::Busy),
        }
    }
}
