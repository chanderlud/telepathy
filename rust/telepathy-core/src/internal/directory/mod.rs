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
mod prompt_limit;
mod state;

pub(crate) use availability::IncomingCandidateLease;
pub(crate) use continuity::{
    InFlightDial, InFlightDials, IncomingOffers, OfferOver, REDRIVE_WINDOW, WithdrawnOffers,
};
pub(crate) use state::{
    Admission, CallStart, DirectoryState, IncomingReservation, Rearm, Replacement, Retirement,
    SessionRelation, StatusDecision,
};

use crate::internal::Result;
use crate::internal::call::slot::{Activation, CallId, CallSlot, EndNotice, PromptOffer};
use crate::internal::frontend_events::{FrontendEvents, Observation};
use crate::internal::media::AudioControls;
use crate::internal::media::audio::StagedCallInput;
use crate::internal::runtime::{DialQueue, RuntimeIntent};
use crate::internal::session::SessionState;
use crate::types::SessionStatus;
use futures_util::StreamExt;
use iroh::PublicKey;
use std::sync::{Arc, Mutex as StdMutex};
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
    withdrawn: WithdrawnOffers,
    incoming_offers: IncomingOffers,
    dials: InFlightDials,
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
            withdrawn: state.withdrawn.clone(),
            incoming_offers: state.incoming_offers.clone(),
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

    // Registries the offer bookkeeping uses directly.

    pub(crate) fn withdrawn(&self) -> &WithdrawnOffers {
        &self.withdrawn
    }

    pub(crate) fn incoming_offers(&self) -> &IncomingOffers {
        &self.incoming_offers
    }

    /// Records that the caller withdrew `offer_id` and ends a call that waits for it.
    pub(crate) fn withdraw_incoming(&self, peer: PublicKey, offer_id: u64) {
        self.call_slot
            .withdraw(peer, offer_id, &self.incoming_offers);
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

    /// See [`DirectoryState::report_session_again`]. A closed directory has no session.
    pub(crate) async fn report_session_again(&self, peer: PublicKey) -> bool {
        self.turn(move |state| state.report_session_again(peer))
            .await
            .unwrap_or(false)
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

    /// Decides whether the frontend hears `status` for an outbound connection and emits
    /// it in the same turn, so it is ordered against the drain's `Stopped` and against a
    /// session's own status. With `wait`, also returns the receiver that resolves once
    /// the frontend has answered. A closed directory reports every status stale.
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

    // Direct attempts.

    pub(crate) async fn begin_direct_attempt(&self, peer: PublicKey) -> u64 {
        self.turn(move |state| state.begin_direct_attempt(peer))
            .await
            .unwrap_or(0)
    }

    /// Records a public start's attempt and enqueues its dial in one turn,
    /// provided `revision` and `queue` still identify the live iteration and
    /// `peer_token` shows the contact was not removed since the start recorded it.
    pub(crate) async fn submit_start(
        &self,
        runtime: Arc<RuntimeIntent>,
        revision: u64,
        peer_token: CancellationToken,
        queue: DialQueue,
        permit: OwnedPermit<(PublicKey, u64)>,
        peer: PublicKey,
    ) -> Result<()> {
        self.turn(move |state| {
            if !state.is_accepting() {
                return Err(crate::internal::error::ErrorKind::RuntimeNotReady.into());
            }
            runtime.submit_if_current(revision, peer, &peer_token, &queue, || {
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

    /// Runs `announce_stopped` and drains the directory, in one turn. A session's
    /// connection status is decided and emitted in a turn too
    /// ([`Self::report_connected`]), so none can follow the announcement.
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

    /// Tells the frontend where `session_id`'s connection runs, while it is the peer's
    /// current session, has not finished and the directory has not drained. Deciding and
    /// emitting in one turn orders the status before the drain's `Stopped` and before
    /// whatever follows the session's retirement. The session's monitor calls this only
    /// for a path the frontend has not heard.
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

    // Pending direct-call ownership. A closed directory behaves as if the
    // session were absent.

    /// Whether `session_id` may place the user's call `id` now.
    pub(crate) async fn may_place(&self, peer: PublicKey, session_id: Uuid, id: CallId) -> bool {
        self.turn(move |state| state.may_place(peer, session_id, id))
            .await
            .unwrap_or(false)
    }

    /// Claims the call slot for an incoming offer (see [`DirectoryState::reserve_incoming`]).
    /// A requester that goes away leaves an open prompt to its deadline.
    pub(crate) async fn reserve_incoming(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        offer: PromptOffer,
        ringtone: Option<Vec<u8>>,
    ) -> IncomingReservation {
        self.turn(move |state| state.reserve_incoming(peer, session_id, offer, ringtone))
            .await
            .unwrap_or(IncomingReservation::Stale { absent: true })
    }

    /// Ends the call `id` if it still rings (see [`DirectoryState::end_ringing`]). A closed
    /// directory has ended every such call.
    pub(crate) async fn end_ringing(&self, peer: PublicKey, session_id: Uuid, id: CallId) {
        _ = self
            .turn(move |state| state.end_ringing(peer, session_id, id))
            .await;
    }

    pub(crate) async fn activate_call(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        id: CallId,
        answered: Option<u64>,
    ) -> Activation {
        self.turn(move |state| state.activate_call(peer, session_id, id, answered))
            .await
            .unwrap_or(Activation::CallOver)
    }

    /// Settles the call `id` that a negotiation gives up (see [`DirectoryState::settle`]). A
    /// closed directory has no session that could continue it.
    pub(crate) async fn settle(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        id: CallId,
        session_lost: bool,
        notice: EndNotice,
    ) {
        let in_turn = notice.clone();
        let settled = self
            .turn(move |state| state.settle(peer, session_id, id, session_lost, in_turn))
            .await;
        if settled.is_err() {
            self.call_slot.settle(id, session_id, false, notice);
        }
    }

    pub(crate) async fn end_call_on_session_error(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        notice: EndNotice,
    ) {
        _ = self
            .turn(move |state| state.end_call_on_session_error(peer, session_id, notice))
            .await;
    }

    pub(crate) async fn rearm_pending_outgoing(&self, peer: PublicKey, session_id: Uuid) -> Rearm {
        self.turn(move |state| state.rearm_pending_outgoing(peer, session_id))
            .await
            .unwrap_or(Rearm::NotPending)
    }

    // Public starts.

    /// Starts a public call in one turn (see [`DirectoryState::start_call`]).
    /// A cancellation or a requester that went away before the turn ran
    /// changes nothing. Once the turn ran, the session owns the call, so a
    /// requester dropped after it leaves nothing to undo. A closed directory
    /// has no session.
    pub(crate) async fn start_call(
        &self,
        peer: PublicKey,
        operation: CancellationToken,
        input: StagedCallInput,
    ) -> CallStart {
        let (reply, response) = oneshot::channel();
        let sent = self
            .turns
            .send(Box::new(move |state| {
                if reply.is_closed() {
                    debug!(event = "start_call_abandoned_before_turn", peer.id = %peer);
                    return;
                }
                _ = reply.send(state.start_call(peer, operation.is_cancelled(), &input));
            }))
            .await;
        if sent.is_err() {
            return CallStart::NoSession;
        }
        response.await.unwrap_or(CallStart::NoSession)
    }
}

/// The directory task. The iteration spawns it before preload and joins it
/// after its workers.
pub(crate) struct DirectoryTask {
    state: DirectoryState,
    turns: mpsc::Receiver<Turn>,
    exited: CancellationToken,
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
pub(crate) struct CurrentDirectory(StdMutex<Directories>);

impl CurrentDirectory {
    fn lock(&self) -> std::sync::MutexGuard<'_, Directories> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn get(&self) -> Option<DirectoryHandle> {
        self.lock().live.clone()
    }

    /// Makes `directory` the live one, for an iteration that runs as `identity`. It goes on
    /// telling the peers of an earlier iteration that the user hung up. Another identity must
    /// not, because that would tell them who else the user is.
    pub(crate) fn install(&self, directory: &DirectoryHandle, identity: PublicKey) {
        let mut directories = self.lock();
        directories.live = Some(directory.clone());
        let withdrawn = directory.withdrawn().clone();
        match directories.withdrawn.replace((identity, withdrawn)) {
            Some((earlier, withdrawn)) if earlier == identity => {
                directory.withdrawn().continue_from(&withdrawn);
            }
            _ => {}
        }
    }

    /// Forgets the hang-ups to a deleted contact, which the next iteration would repeat. Between
    /// two iterations no directory is there to do it.
    pub(crate) fn forget_hang_ups(&self, peer: PublicKey) {
        if let Some((_, withdrawn)) = &self.lock().withdrawn {
            withdrawn.clear_peer(peer);
        }
    }

    pub(crate) fn withdraw(&self, directory: &DirectoryHandle) {
        self.lock().live.take_if(|live| live.is_same(directory));
    }

    /// The current session with `peer` in the live iteration. The handle
    /// observes that session; it never authorizes a change to the directory.
    pub(crate) async fn session(&self, peer: &PublicKey) -> Option<Arc<SessionState>> {
        self.get()?.session(peer).await
    }

    /// Records that the user hung up on the own `offer_id` to `peer`. It may be parked on the
    /// callee's side by a dial collision, and then a replacement session delivers the hang-up.
    pub(crate) fn record_withdrawn_offer(&self, peer: PublicKey, offer_id: u64) {
        if let Some(directory) = self.get() {
            directory.withdrawn().record(peer, offer_id);
        }
    }
}

#[derive(Default)]
struct Directories {
    live: Option<DirectoryHandle>,
    /// The hang-ups of the latest iteration, and the identity they belong to.
    withdrawn: Option<(PublicKey, WithdrawnOffers)>,
}

/// The room can signal the current sessions and validate a joining transport.
/// Neither operation exposes a session handle. A room can outlive one
/// iteration, so it always asks the live directory.
#[derive(Clone)]
pub(crate) struct RoomSessions(Arc<CurrentDirectory>);

impl RoomSessions {
    pub(crate) fn new(directories: Arc<CurrentDirectory>) -> Self {
        Self(directories)
    }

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

#[cfg(test)]
mod tests;
