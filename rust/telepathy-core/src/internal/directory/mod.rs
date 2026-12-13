//! Ownership of the current session for each peer.
//!
//! Each manager iteration runs one directory task. The task owns
//! [`DirectoryState`] and applies one synchronous turn at a time from a bounded
//! mailbox: publication, deferral, promotion, retirement and pending
//! direct-call ownership. Callers run the returned effects afterwards. Workers
//! and requests are bound to the iteration whose handle they hold, so a late
//! completion can only reach that iteration's closed directory.
mod availability;
mod candidates;
pub(crate) mod collision;
mod continuity;
mod prompts;
mod state;
#[cfg(test)]
mod tests;

pub(crate) use availability::IncomingCandidateLease;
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
use futures_util::StreamExt;
use iroh::PublicKey;
use std::sync::{Arc, Mutex as StdMutex};
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::mpsc::{self, OwnedPermit};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};
use uuid::Uuid;

/// Turns the mailbox holds before a sender waits. Every turn is synchronous,
/// so the queue drains as fast as the task is scheduled.
pub(crate) const DIRECTORY_QUEUE_CAPACITY: usize = 64;

type Turn = Box<dyn FnOnce(&mut DirectoryState) + Send>;

/// The directory has closed: its iteration drained or the task exited.
#[derive(Debug)]
pub(crate) struct DirectoryClosed;

/// Address of one iteration's directory. Every method is one turn; none holds
/// the directory across an await.
#[derive(Clone)]
pub(crate) struct DirectoryHandle {
    turns: mpsc::Sender<Turn>,
    exited: CancellationToken,
    call_slot: CallSlot,
    prompts: PendingAcceptTransferRegistry,
    answers: AcceptedAnswerRegistry,
    offers: OutgoingOffers,
    withdrawn: WithdrawnOffers,
    dials: InFlightDials,
}

/// The directory task. The iteration spawns it before preload and joins it
/// after its workers.
pub(crate) struct DirectoryTask {
    state: DirectoryState,
    turns: mpsc::Receiver<Turn>,
    exited: CancellationToken,
}

impl DirectoryHandle {
    pub(crate) fn new(call_slot: CallSlot, audio: Arc<AudioControls>) -> (Self, DirectoryTask) {
        let state = DirectoryState::new(call_slot.clone(), audio);
        let (turns, receiver) = mpsc::channel(DIRECTORY_QUEUE_CAPACITY);
        let exited = CancellationToken::new();
        let handle = Self {
            turns,
            exited: exited.clone(),
            call_slot,
            prompts: state.prompts.clone(),
            answers: state.answers.clone(),
            offers: state.offers.clone(),
            withdrawn: state.withdrawn.clone(),
            dials: state.dials.clone(),
        };
        let task = DirectoryTask {
            state,
            turns: receiver,
            exited,
        };
        (handle, task)
    }

    fn is_same(&self, other: &Self) -> bool {
        self.turns.same_channel(&other.turns)
    }

    async fn turn<T: Send + 'static>(
        &self,
        transition: impl FnOnce(&mut DirectoryState) -> T + Send + 'static,
    ) -> std::result::Result<T, DirectoryClosed> {
        let (reply, response) = oneshot::channel();
        self.turns
            .send(Box::new(move |state| {
                _ = reply.send(transition(state));
            }))
            .await
            .map_err(|_| DirectoryClosed)?;
        response.await.map_err(|_| DirectoryClosed)
    }

    /// Runs a turn whose result carries ownership. The reply runs `undo` if it
    /// is dropped unread: in the turn when the requester has already gone, or
    /// later when the requester goes before reading a delivered reply. A
    /// dropped request therefore never strands a reservation.
    async fn turn_or_undo<T: Send + 'static>(
        &self,
        transition: impl FnOnce(&mut DirectoryState) -> T + Send + 'static,
        undo: impl FnOnce(T) + Send + 'static,
    ) -> std::result::Result<T, DirectoryClosed> {
        self.turn(move |state| Unclaimed::new(transition(state), undo))
            .await
            .map(Unclaimed::claim)
    }

    /// Resolves once the directory task has exited.
    pub(crate) async fn exited(&self) {
        self.exited.cancelled().await;
    }

    /// Stops accepting turns and waits for the task to exit. Turns already
    /// queued run first.
    pub(crate) async fn close(&self) {
        _ = self.turn(DirectoryState::close).await;
        self.exited().await;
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

    // Observations. A closed directory has no sessions.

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

    pub(crate) async fn replacement_progress(
        &self,
        peer: PublicKey,
        session_id: Uuid,
    ) -> ReplacementProgress {
        self.turn(move |state| state.replacement_progress(peer, session_id))
            .await
            .unwrap_or(ReplacementProgress::None)
    }

    pub(crate) async fn has_candidate(&self, peer: PublicKey, predecessor: Uuid) -> bool {
        self.turn(move |state| state.has_candidate(peer, predecessor))
            .await
            .unwrap_or(false)
    }

    pub(crate) async fn claim_terminal_resolution(&self, peer: PublicKey, predecessor: Uuid) {
        _ = self
            .turn(move |state| state.claim_terminal_resolution(peer, predecessor))
            .await;
    }

    // Outbound status generations. A closed directory reports every status stale.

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

    pub(crate) async fn outbound_status(
        &self,
        peer: PublicKey,
        generation: u64,
        inactive: bool,
    ) -> StatusDecision {
        self.turn(move |state| state.outbound_status(peer, generation, inactive))
            .await
            .unwrap_or(StatusDecision::Stale)
    }

    pub(crate) async fn inactive_status(
        &self,
        peer: PublicKey,
        session_generation: u64,
    ) -> StatusDecision {
        self.turn(move |state| state.inactive_status(peer, session_generation))
            .await
            .unwrap_or(StatusDecision::Stale)
    }

    // Direct attempts.

    pub(crate) async fn begin_direct_attempt(&self, peer: PublicKey) -> u64 {
        self.turn(move |state| state.begin_direct_attempt(peer))
            .await
            .unwrap_or(0)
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
            if !state.is_accepting() {
                return Err(crate::internal::error::ErrorKind::RuntimeNotReady.into());
            }
            runtime.submit_if_current(revision, &queue, || {
                let attempt_id = state.begin_direct_attempt(peer);
                permit.send((peer, attempt_id));
            })
        })
        .await
        .unwrap_or_else(|DirectoryClosed| {
            Err(crate::internal::error::ErrorKind::RuntimeNotReady.into())
        })
    }

    pub(crate) async fn complete_direct_attempt(&self, peer: PublicKey, attempt_id: u64) {
        _ = self
            .turn(move |state| state.complete_direct_attempt(peer, attempt_id))
            .await;
    }

    pub(crate) async fn is_current_direct_attempt(&self, peer: PublicKey, attempt_id: u64) -> bool {
        self.turn(move |state| state.is_current_direct_attempt(peer, attempt_id))
            .await
            .unwrap_or(false)
    }

    /// Counts an inbound connection against the peer's live direct attempt
    /// until the returned lease drops.
    pub(crate) async fn hand_off_incoming_candidate(
        &self,
        peer: PublicKey,
    ) -> Option<IncomingCandidateLease> {
        self.turn(move |state| state.hand_off_incoming_candidate(peer))
            .await
            .ok()
            .flatten()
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

    pub(crate) async fn retire(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        awaited: Option<Uuid>,
    ) -> Result<Retirement> {
        self.turn(move |state| state.retire(peer, session_id, awaited))
            .await
            .unwrap_or(Ok(Retirement::Done {
                still_current: false,
                pending_call_ended: false,
            }))
    }

    pub(crate) async fn stop_peer(&self, peer: PublicKey) -> Option<Arc<SessionState>> {
        self.turn(move |state| state.stop_peer(peer))
            .await
            .ok()
            .flatten()
    }

    pub(crate) async fn drain(&self) -> Vec<Arc<SessionState>> {
        self.turn(DirectoryState::drain).await.unwrap_or_default()
    }

    // Pending direct-call ownership. A closed directory behaves as if the
    // session were absent.

    pub(crate) async fn reserve_outgoing(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        stop_session: CancellationToken,
    ) -> Result<OutgoingSlotDecision> {
        self.turn_or_undo(
            move |state| state.reserve_outgoing(peer, session_id, stop_session.is_cancelled()),
            |decision| {
                if let Ok(OutgoingSlotDecision::Acquired(slot)) = decision {
                    release_abandoned(slot);
                }
            },
        )
        .await
        .unwrap_or(Ok(OutgoingSlotDecision::SessionStopped))
    }

    pub(crate) async fn reserve_incoming(
        &self,
        peer: PublicKey,
        session_id: Uuid,
    ) -> Result<IncomingReservation> {
        self.turn_or_undo(
            move |state| state.reserve_incoming(peer, session_id),
            |reservation| {
                if let Ok(IncomingReservation::Acquired(slot)) = reservation {
                    release_abandoned(slot);
                }
            },
        )
        .await
        .unwrap_or(Ok(IncomingReservation::Stale { absent: true }))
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
        // The slot travels in a cell so that a turn which never runs (the
        // directory closed) leaves it with this caller.
        let cell = Arc::new(StdMutex::new(Some(slot)));
        let shared = Arc::clone(&cell);
        let outcome = self
            .turn(move |state| {
                let mut shared = shared
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                match shared.take() {
                    Some(slot) => state
                        .release_pending(peer, session_id, slot)
                        .map(|retained| *shared = retained),
                    None => Ok(()),
                }
            })
            .await;
        let remaining = cell
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        match outcome {
            Ok(result) => {
                *pending_slot = remaining;
                result
            }
            // A closed directory has no current session for this peer.
            Err(DirectoryClosed) => match remaining {
                Some(slot) if slot.can_release_if_session_absent() => slot.release(),
                remaining => {
                    *pending_slot = remaining;
                    Ok(())
                }
            },
        }
    }

    pub(crate) async fn release_pending_if_current(
        &self,
        peer: PublicKey,
        session_id: Uuid,
    ) -> Result<()> {
        self.turn(move |state| state.release_pending_if_current(peer, session_id))
            .await
            .unwrap_or(Ok(()))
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
            .unwrap_or(Ok(None))
    }

    pub(crate) async fn rearm_pending_outgoing(
        &self,
        peer: PublicKey,
        session_id: Uuid,
    ) -> Result<Rearm> {
        self.turn(move |state| state.rearm_pending_outgoing(peer, session_id))
            .await
            .unwrap_or(Ok(Rearm::NotPending))
    }

    // Public starts.

    /// Validates the current session and reserves or matches the slot in one
    /// turn. A reservation whose requester has gone is released at once.
    /// Releasing the exact generation is enough: the directory's provisional
    /// marker for it can never match a later call.
    pub(crate) async fn reserve_call(&self, peer: PublicKey) -> Result<CallReservation> {
        let call_slot = self.call_slot.clone();
        self.turn_or_undo(
            move |state| state.reserve_call(peer),
            move |reservation| {
                if let Ok(CallReservation::Reserved { owner: Some(owner) }) = reservation {
                    debug!(
                        event = "start_call_reservation_abandoned",
                        generation = owner.generation
                    );
                    if let Err(error) = call_slot.release_if_match(owner) {
                        warn!(event = "start_call_abandoned_release_failed", error = %error);
                    }
                }
            },
        )
        .await
        .unwrap_or(Ok(CallReservation::NoSession))
    }

    /// Hands a reserved start to the current session, or releases the
    /// reservation when there is none. A closed directory has no session.
    pub(crate) async fn hand_off_call(
        &self,
        peer: PublicKey,
        owner: Option<CallSlotSnapshot>,
    ) -> Result<bool> {
        match self
            .turn(move |state| state.hand_off_call(peer, owner))
            .await
        {
            Ok(result) => result,
            Err(DirectoryClosed) => {
                if let Some(owner) = owner {
                    self.call_slot.release_if_match(owner)?;
                }
                Ok(false)
            }
        }
    }

    pub(crate) async fn cancel_call(&self, owner: Option<CallSlotSnapshot>) -> Result<()> {
        match self.turn(move |state| state.cancel_call(owner)).await {
            Ok(result) => result,
            Err(DirectoryClosed) => {
                if let Some(owner) = owner {
                    self.call_slot.release_if_match(owner)?;
                }
                Ok(())
            }
        }
    }
}

/// A turn result that owns something its requester must take over. Dropping
/// it unclaimed hands the value to `undo`.
struct Unclaimed<T, U: FnOnce(T)>(Option<(T, U)>);

impl<T, U: FnOnce(T)> Unclaimed<T, U> {
    fn new(value: T, undo: U) -> Self {
        Self(Some((value, undo)))
    }

    fn claim(mut self) -> T {
        let (value, _) = self.0.take().expect("a reply is claimed once");
        value
    }
}

impl<T, U: FnOnce(T)> Drop for Unclaimed<T, U> {
    fn drop(&mut self) {
        if let Some((value, undo)) = self.0.take() {
            undo(value);
        }
    }
}

fn release_abandoned(slot: PendingDirectCallSlot) {
    debug!(event = "directory_reservation_abandoned");
    if let Err(error) = slot.release() {
        warn!(event = "directory_reservation_release_failed", error = %error);
    }
}

impl DirectoryTask {
    /// Applies turns and worker completions until closed. Completions are
    /// polled alongside turns, so a lease dropped while the mailbox is full is
    /// still observed. Exiting for any reason, including a panic in a turn,
    /// cancels `exited` and signals every session and candidate the state
    /// still holds; the iteration treats an unexpected exit as fatal.
    pub(crate) async fn run(self) {
        // Declared first so it drops last: whoever observes `exited` also
        // observes the state's cleanup.
        let _exited = self.exited.clone().drop_guard();
        let DirectoryTask {
            mut state,
            mut turns,
            ..
        } = self;
        while !state.is_closed() {
            select! {
                biased;
                Some(completion) = state.completions.next(),
                    if !state.completions.is_empty() =>
                {
                    state.complete(completion);
                }
                turn = turns.recv() => match turn {
                    Some(turn) => turn(&mut state),
                    None => break,
                },
            }
        }
        // Turns still queued after close see a closed mailbox and report it.
        turns.close();
        while let Ok(turn) = turns.try_recv() {
            drop(turn);
        }
        state.close();
    }
}

/// The live iteration's directory, for public operations that are not bound
/// to an iteration. It is installed before preload and withdrawn only after
/// the directory closes, so cleanup requests reach it throughout the drain.
#[derive(Default)]
pub(crate) struct CurrentDirectory(StdMutex<Option<DirectoryHandle>>);

impl CurrentDirectory {
    pub(crate) fn get(&self) -> Option<DirectoryHandle> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(crate) fn install(&self, directory: &DirectoryHandle) {
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(directory.clone());
    }

    pub(crate) fn withdraw(&self, directory: &DirectoryHandle) {
        let mut current = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if current.as_ref().is_some_and(|live| live.is_same(directory)) {
            *current = None;
        }
    }
}

/// The room can signal the current sessions and validate a joining transport.
/// Neither operation exposes a session handle. A room can outlive one
/// iteration, so it always asks the live directory.
#[derive(Clone)]
pub(crate) struct RoomSessions(Arc<CurrentDirectory>);

impl RoomSessions {
    pub(crate) async fn notify_members(&self, members: &[PublicKey], generation: u64) {
        if let Some(directory) = self.0.get() {
            directory.notify_members(members.to_vec(), generation).await;
        }
    }

    pub(crate) async fn is_current(&self, peer: PublicKey, id: Uuid) -> bool {
        let relation = match self.0.get() {
            Some(directory) => directory.relation(peer, id).await,
            None => SessionRelation::Absent,
        };
        match relation {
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
        RoomSessions(Arc::clone(&self.directories))
    }

    /// Records that the user hung up on the pending outgoing call to `peer`.
    pub(crate) fn record_withdrawn_offer(&self, peer: PublicKey) {
        if let Some(directory) = self.directory() {
            directory.withdrawn().record(peer);
        }
    }

    /// The live iteration's directory, if the manager is running one.
    pub(crate) fn directory(&self) -> Option<DirectoryHandle> {
        self.directories.get()
    }

    /// The current session with `peer`. The handle observes that session;
    /// it never authorizes a change to the directory.
    pub async fn session(&self, peer: &PublicKey) -> Option<Arc<SessionState>> {
        self.directory()?.session(peer).await
    }

    /// The UUID of the current session with `peer`.
    pub async fn session_id(&self, peer: &PublicKey) -> Option<Uuid> {
        self.session(peer).await.map(|session| session.id)
    }

    /// Emits the session status for an outbound connection unless a newer
    /// attempt superseded it or a live session makes `Inactive` stale.
    pub(crate) async fn emit_outbound_status(
        &self,
        directory: &DirectoryHandle,
        peer: PublicKey,
        generation: u64,
        status: SessionStatus,
    ) {
        let inactive = matches!(status, SessionStatus::Inactive);
        match directory.outbound_status(peer, generation, inactive).await {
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
    pub(crate) async fn emit_inactive(
        &self,
        directory: &DirectoryHandle,
        peer: PublicKey,
        session_generation: u64,
    ) {
        match directory.inactive_status(peer, session_generation).await {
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
}
