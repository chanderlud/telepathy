//! Ownership of the current session for each peer.
//!
//! The directory decides publication, deferral, promotion, retirement and
//! pending direct-call ownership. Each decision is one synchronous turn on
//! [`DirectoryState`]; callers run the returned effects afterwards.
mod availability;
mod candidates;
pub(crate) mod collision;
mod continuity;
mod prompts;
mod state;

pub(crate) use continuity::{InFlightDial, InFlightDials, OutgoingOffers, WithdrawnOffers};
pub(crate) use prompts::{
    AcceptPromptGuard, AcceptedAnswerRegistry, PendingAcceptTransferRegistry,
};
pub(crate) use state::{
    Admission, CallReservation, DirectoryState, IncomingReservation, Rearm, ReplacementProgress,
    Retirement, SessionErrorEnd, SessionRelation, StatusDecision,
};

use crate::internal::Result;
use crate::internal::call::slot::{
    CallSlot, CallSlotSnapshot, OutgoingSlotDecision, PendingDirectCallSlot,
};
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::media::AudioControls;
use crate::internal::runtime::{DialQueue, RuntimeIntent, TelepathyCore};
use crate::internal::session::SessionState;
use crate::types::SessionStatus;
use iroh::PublicKey;
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use telepathy_audio::devices::AudioHost;
use tokio::sync::mpsc::OwnedPermit;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};
use uuid::Uuid;

/// Address of the directory. Every method is one turn; none holds the
/// directory across an await.
#[derive(Clone)]
pub(crate) struct DirectoryHandle {
    state: Arc<StdMutex<DirectoryState>>,
    prompts: PendingAcceptTransferRegistry,
    answers: AcceptedAnswerRegistry,
    offers: OutgoingOffers,
    withdrawn: WithdrawnOffers,
    dials: InFlightDials,
}

impl DirectoryHandle {
    pub(crate) fn new(call_slot: CallSlot, audio: Arc<AudioControls>) -> Self {
        let state = DirectoryState::new(call_slot, audio);
        Self {
            prompts: state.prompts.clone(),
            answers: state.answers.clone(),
            offers: state.offers.clone(),
            withdrawn: state.withdrawn.clone(),
            dials: state.dials.clone(),
            state: Arc::new(StdMutex::new(state)),
        }
    }

    fn lock(&self) -> MutexGuard<'_, DirectoryState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    async fn turn<T>(&self, transition: impl FnOnce(&mut DirectoryState) -> T) -> T {
        transition(&mut self.lock())
    }

    // Registries the synchronous prompt guard and offer bookkeeping use directly.

    pub(crate) fn prompts(&self) -> &PendingAcceptTransferRegistry {
        &self.prompts
    }

    pub(crate) fn answers(&self) -> &AcceptedAnswerRegistry {
        &self.answers
    }

    pub(crate) fn offers(&self) -> &OutgoingOffers {
        &self.offers
    }

    pub(crate) fn withdrawn(&self) -> &WithdrawnOffers {
        &self.withdrawn
    }

    pub(crate) fn dials(&self) -> &InFlightDials {
        &self.dials
    }

    // Observations.

    pub(crate) async fn session(&self, peer: &PublicKey) -> Option<Arc<SessionState>> {
        let peer = *peer;
        self.turn(move |state| state.session(&peer)).await
    }

    pub(crate) async fn relation(&self, peer: PublicKey, session_id: Uuid) -> SessionRelation {
        self.turn(move |state| state.relation(peer, session_id))
            .await
    }

    pub(crate) async fn is_current(&self, peer: PublicKey, session_id: Uuid) -> bool {
        self.relation(peer, session_id).await == SessionRelation::Current
    }

    pub(crate) async fn sessions(&self) -> Vec<(PublicKey, Arc<SessionState>)> {
        self.turn(|state| state.sessions()).await
    }

    pub(crate) async fn notify_members(&self, members: Vec<PublicKey>, generation: u64) {
        self.turn(move |state| state.notify_members(&members, generation))
            .await
    }

    pub(crate) async fn replacement_progress(
        &self,
        peer: PublicKey,
        session_id: Uuid,
    ) -> ReplacementProgress {
        self.turn(move |state| state.replacement_progress(peer, session_id))
            .await
    }

    pub(crate) async fn has_candidate(&self, peer: PublicKey, predecessor: Uuid) -> bool {
        self.turn(move |state| state.has_candidate(peer, predecessor))
            .await
    }

    pub(crate) async fn claim_terminal_resolution(&self, peer: PublicKey, predecessor: Uuid) {
        self.turn(move |state| state.claim_terminal_resolution(peer, predecessor))
            .await;
    }

    // Outbound status generations.

    pub(crate) async fn begin_outbound_attempt(&self, peer: PublicKey) -> u64 {
        self.turn(move |state| state.begin_outbound_attempt(peer))
            .await
    }

    pub(crate) async fn outbound_generation(&self, peer: PublicKey) -> u64 {
        self.turn(move |state| state.outbound_generation(peer))
            .await
    }

    pub(crate) async fn outbound_status(
        &self,
        peer: PublicKey,
        generation: u64,
        inactive: bool,
    ) -> StatusDecision {
        self.turn(move |state| state.outbound_status(peer, generation, inactive))
            .await
    }

    pub(crate) async fn inactive_status(
        &self,
        peer: PublicKey,
        session_generation: u64,
    ) -> StatusDecision {
        self.turn(move |state| state.inactive_status(peer, session_generation))
            .await
    }

    // Direct attempts.

    pub(crate) async fn begin_direct_attempt(&self, peer: PublicKey) -> u64 {
        self.turn(move |state| state.begin_direct_attempt(peer))
            .await
    }

    /// Records a public start's attempt and enqueues its dial in one turn,
    /// provided `revision` and `queue` still identify the live iteration.
    pub(crate) async fn submit_start(
        &self,
        runtime: Arc<RuntimeIntent>,
        revision: u64,
        queue: DialQueue,
        permit: OwnedPermit<(PublicKey, u64)>,
        peer: PublicKey,
    ) -> Result<()> {
        self.turn(move |state| {
            runtime.submit_if_current(revision, &queue, || {
                let attempt_id = state.begin_direct_attempt(peer);
                permit.send((peer, attempt_id));
            })
        })
        .await
    }

    pub(crate) async fn complete_direct_attempt(&self, peer: PublicKey, attempt_id: u64) {
        self.turn(move |state| state.complete_direct_attempt(peer, attempt_id))
            .await
    }

    pub(crate) async fn is_current_direct_attempt(&self, peer: PublicKey, attempt_id: u64) -> bool {
        self.turn(move |state| state.is_current_direct_attempt(peer, attempt_id))
            .await
    }

    /// Counts an inbound connection against the peer's live direct attempt
    /// until the returned lease drops.
    pub(crate) async fn hand_off_incoming_candidate(
        &self,
        peer: PublicKey,
    ) -> Option<IncomingCandidateLease> {
        let attempt_id = self
            .turn(move |state| state.hand_off_incoming_candidate(peer))
            .await?;
        Some(IncomingCandidateLease {
            directory: self.clone(),
            peer,
            attempt_id,
        })
    }

    // Publication and retirement.

    pub(crate) async fn admit(
        &self,
        peer: PublicKey,
        session: Arc<SessionState>,
        keep_new: bool,
        scopes: [CancellationToken; 2],
    ) -> Admission {
        self.turn(move |state| {
            let stopped = scopes.iter().any(CancellationToken::is_cancelled);
            state.admit(peer, &session, keep_new, stopped)
        })
        .await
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
    }

    pub(crate) async fn restore_room_predecessor(
        &self,
        peer: PublicKey,
        replacement: Uuid,
        predecessor: Arc<SessionState>,
    ) -> bool {
        self.turn(move |state| state.restore_room_predecessor(peer, replacement, &predecessor))
            .await
    }

    pub(crate) async fn retire(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        awaited: Option<Uuid>,
    ) -> Result<Retirement> {
        self.turn(move |state| state.retire(peer, session_id, awaited))
            .await
    }

    pub(crate) async fn stop_peer(&self, peer: PublicKey) -> Option<Arc<SessionState>> {
        self.turn(move |state| state.stop_peer(peer)).await
    }

    pub(crate) async fn drain(&self) -> Vec<Arc<SessionState>> {
        self.turn(|state| state.drain()).await
    }

    // Pending direct-call ownership.

    pub(crate) async fn reserve_outgoing(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        stop_session: CancellationToken,
    ) -> Result<OutgoingSlotDecision> {
        self.turn(move |state| {
            state.reserve_outgoing(peer, session_id, stop_session.is_cancelled())
        })
        .await
    }

    pub(crate) async fn reserve_incoming(
        &self,
        peer: PublicKey,
        session_id: Uuid,
    ) -> Result<IncomingReservation> {
        self.turn(move |state| state.reserve_incoming(peer, session_id))
            .await
    }

    /// Releases a negotiation's exact pending generation when its session may.
    /// A slot this session may not release stays with the caller.
    pub(crate) async fn release_pending(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        pending_slot: &mut Option<PendingDirectCallSlot>,
    ) -> Result<()> {
        let Some(slot) = pending_slot.take() else {
            return Ok(());
        };
        *pending_slot = self
            .turn(move |state| state.release_pending(peer, session_id, slot))
            .await?;
        Ok(())
    }

    pub(crate) async fn release_pending_if_current(
        &self,
        peer: PublicKey,
        session_id: Uuid,
    ) -> Result<()> {
        self.turn(move |state| state.release_pending_if_current(peer, session_id))
            .await
    }

    pub(crate) async fn end_call_on_session_error(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        critical: bool,
        room: bool,
    ) -> Result<Option<SessionErrorEnd>> {
        self.turn(move |state| state.end_call_on_session_error(peer, session_id, critical, room))
            .await
    }

    pub(crate) async fn rearm_pending_outgoing(
        &self,
        peer: PublicKey,
        session_id: Uuid,
    ) -> Result<Rearm> {
        self.turn(move |state| state.rearm_pending_outgoing(peer, session_id))
            .await
    }

    // Public starts.

    pub(crate) async fn reserve_call(&self, peer: PublicKey) -> Result<CallReservation> {
        self.turn(move |state| state.reserve_call(peer)).await
    }

    pub(crate) async fn hand_off_call(
        &self,
        peer: PublicKey,
        owner: Option<CallSlotSnapshot>,
    ) -> Result<bool> {
        self.turn(move |state| state.hand_off_call(peer, owner))
            .await
    }

    pub(crate) async fn cancel_call(&self, owner: Option<CallSlotSnapshot>) -> Result<()> {
        self.turn(move |state| state.cancel_call(owner)).await
    }
}

/// Counts one inbound connection against a peer's direct attempt until dropped.
pub(crate) struct IncomingCandidateLease {
    directory: DirectoryHandle,
    peer: PublicKey,
    attempt_id: u64,
}

impl Drop for IncomingCandidateLease {
    fn drop(&mut self) {
        self.directory
            .lock()
            .release_incoming_candidate(self.peer, self.attempt_id);
    }
}

/// The room can signal the current sessions and validate a joining transport.
/// Neither operation exposes a session handle.
#[derive(Clone)]
pub(crate) struct RoomSessions(DirectoryHandle);

impl RoomSessions {
    pub(crate) async fn notify_members(&self, members: &[PublicKey], generation: u64) {
        self.0.notify_members(members.to_vec(), generation).await;
    }

    pub(crate) async fn is_current(&self, peer: PublicKey, id: Uuid) -> bool {
        match self.0.relation(peer, id).await {
            SessionRelation::Current => return true,
            SessionRelation::Replaced => {
                warn!(event = "room_join_stale_session", peer.id = %peer)
            }
            SessionRelation::Absent => {
                warn!(event = "room_join_missing_session", peer.id = %peer)
            }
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
        RoomSessions(self.directory.clone())
    }

    /// The current session with `peer`. The handle observes that session;
    /// it never authorizes a change to the directory.
    pub async fn session(&self, peer: &PublicKey) -> Option<Arc<SessionState>> {
        self.directory.session(peer).await
    }

    /// The UUID of the current session with `peer`.
    pub async fn session_id(&self, peer: &PublicKey) -> Option<Uuid> {
        self.session(peer).await.map(|session| session.id)
    }

    /// Emits the session status for an outbound connection unless a newer
    /// attempt superseded it or a live session makes `Inactive` stale.
    pub(crate) async fn emit_outbound_status(
        &self,
        peer: PublicKey,
        generation: u64,
        status: SessionStatus,
    ) {
        let inactive = matches!(status, SessionStatus::Inactive);
        match self
            .directory
            .outbound_status(peer, generation, inactive)
            .await
        {
            StatusDecision::Emit => self.callbacks.session_status(status, peer).await,
            StatusDecision::Stale => debug!(
                event = "outbound_session_status_stale",
                peer.id = %peer,
                generation,
                ?status
            ),
            StatusDecision::SuppressedActiveSession => debug!(
                event = "outbound_session_status_suppressed_active_session",
                peer.id = %peer,
                generation
            ),
        }
    }

    /// Emits `Inactive` for a retired session unless a newer attempt or
    /// session for the peer exists.
    pub(crate) async fn emit_inactive(&self, peer: PublicKey, session_generation: u64) {
        match self
            .directory
            .inactive_status(peer, session_generation)
            .await
        {
            StatusDecision::Emit => {
                self.callbacks
                    .session_status(SessionStatus::Inactive, peer)
                    .await
            }
            StatusDecision::Stale => debug!(
                event = "session_inactive_stale_outbound_attempt",
                peer.id = %peer,
                session_generation
            ),
            StatusDecision::SuppressedActiveSession => debug!(
                event = "session_inactive_suppressed_active_session",
                peer.id = %peer,
                session_generation
            ),
        }
    }

    /// Ends every session. The directory detaches and signals them in one
    /// turn; video teardown follows outside it.
    pub(crate) async fn reset_sessions(&self) {
        for session in self.directory.drain().await {
            session.teardown().await;
        }
    }
}
