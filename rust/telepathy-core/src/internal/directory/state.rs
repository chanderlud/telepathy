//! The directory's private state and its synchronous transitions.
//!
//! Every decision that reads the current session for a peer and then changes
//! ownership happens in one call here. No transition awaits; callers run the
//! returned effects (teardown, callbacks, network writes) afterwards.
use super::availability::{Availability, IncomingCandidateLease};
use super::candidates::{
    PendingSessionCandidateLease, PendingSessionCandidateRegistry,
    PendingSessionCandidateResolution, PendingSessionCandidateResolutionOutcome,
};
use super::continuity::{InFlightDials, IncomingOffers, OutgoingOffers, WithdrawnOffers};
use super::held_call::{HeldCall, HeldCalls};
use super::prompts::{PARKED_ACCEPT_TRANSFER_TIMEOUT, PendingAcceptTransferRegistry};
use crate::internal::Result;
use crate::internal::call::slot::{
    CallSlot, CallSlotAcquireResult, CallSlotSnapshot, CallSlotState, OutgoingSlotDecision,
    PendingDirectCallSlot,
};
use crate::internal::media::AudioControls;
use crate::internal::media::audio::StagedCallInput;
use crate::internal::session::SessionState;
use futures_util::future::BoxFuture;
use futures_util::stream::FuturesUnordered;
use iroh::PublicKey;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{oneshot, watch};
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
use tracing::warn;
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

/// How a session relates to the current entry for its peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionRelation {
    Current,
    Absent,
    Replaced,
}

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
    /// The live predecessor keeps the peer and no candidate can wait.
    KeptExisting { predecessor: Arc<SessionState> },
}

/// One step of retiring a finished session.
pub(crate) enum Retirement {
    /// A deferred candidate behind this session has not resolved yet.
    WaitForCandidate(PendingSessionCandidateResolution),
    Done {
        still_current: bool,
        /// This retirement released the slot of an outgoing call that no session can
        /// place any more, and the user has to hear it.
        pending_call_ended: bool,
    },
}

/// Sessions the directory no longer has, whose asynchronous teardown the caller finishes.
#[derive(Default)]
pub(crate) struct Detached {
    pub(crate) sessions: Vec<Arc<SessionState>>,
    /// The user's own unanswered call ended with them, and the user has to hear it.
    pub(crate) call_ended: bool,
}

/// Slot decision for an incoming direct `Hello`.
pub(crate) enum IncomingReservation {
    /// This session is not current. `absent` means no session replaced it.
    Stale {
        absent: bool,
    },
    Acquired {
        slot: PendingDirectCallSlot,
        /// The user already accepted this offer on a session this one replaced.
        accepted: bool,
    },
    Busy(CallSlotSnapshot),
}

/// Outcome of a public start's directory turn.
pub(crate) enum CallStart {
    /// The operation was cancelled before the turn ran. Nothing changed.
    Cancelled,
    /// No session, and nothing in flight can publish one.
    NoSession,
    /// No session can take the call yet, but one may be published soon. The receiver
    /// was subscribed in the same turn as this decision.
    Wait(watch::Receiver<u64>),
    Busy,
    /// A session already owns an outgoing call to this peer.
    InProgress,
    /// The start acquired the slot, or matched the peer's pending offer, and
    /// the current session was notified with that generation. The session
    /// owns the call from here; the user ends it with `end_call`.
    Started,
}

/// Which pending or active call a session error ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionErrorEnd {
    Active,
    PendingOutgoing,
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

/// Outcome of re-driving a pending outgoing call on a new session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rearm {
    NotPending,
    NotCurrent,
    Notified,
}

/// Worker lifetimes the directory observes alongside its turns.
pub(crate) enum Completion {
    IncomingCandidate { peer: PublicKey, attempt_id: u64 },
}

/// Whether a session status may reach the frontend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StatusDecision {
    Emit,
    Stale,
    SuppressedActiveSession,
}

pub(crate) struct DirectoryState {
    call_slot: CallSlot,
    audio: Arc<AudioControls>,
    sessions: HashMap<PublicKey, Arc<SessionState>>,
    /// Monotonic outbound dial generation per peer; stale attempts emit no status.
    outbound: HashMap<PublicKey, u64>,
    availability: Availability,
    changes: watch::Sender<u64>,
    pub(super) candidates: PendingSessionCandidateRegistry,
    pub(super) prompts: PendingAcceptTransferRegistry,
    pub(super) offers: OutgoingOffers,
    pub(super) withdrawn: WithdrawnOffers,
    pub(super) incoming_offers: IncomingOffers,
    pub(super) held_calls: HeldCalls,
    pub(super) dials: InFlightDials,
    /// Set by the drain: cleanup continues, new admissions and starts do not.
    draining: bool,
    closed: bool,
    pub(super) completions: FuturesUnordered<BoxFuture<'static, Completion>>,
}

impl DirectoryState {
    pub(crate) fn new(call_slot: CallSlot, audio: Arc<AudioControls>) -> Self {
        Self {
            held_calls: HeldCalls::new(call_slot.clone()),
            call_slot,
            audio,
            sessions: HashMap::new(),
            outbound: HashMap::new(),
            availability: Availability::default(),
            changes: watch::channel(0).0,
            candidates: Default::default(),
            prompts: Default::default(),
            offers: Default::default(),
            withdrawn: Default::default(),
            incoming_offers: Default::default(),
            dials: Default::default(),
            draining: false,
            closed: false,
            completions: FuturesUnordered::new(),
        }
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed
    }

    /// Whether new admissions, starts and reservations are still accepted.
    pub(crate) fn is_accepting(&self) -> bool {
        !self.draining && !self.closed
    }

    /// Stops the task after this turn. Anything still waiting on a candidate
    /// or an attempt wakes now.
    pub(crate) fn close(&mut self) {
        self.closed = true;
        self.draining = true;
        self.candidates.cancel_all();
        let changed = self.availability.terminalize_all();
        self.changed(changed.0);
    }

    pub(crate) fn complete(&mut self, completion: Completion) {
        match completion {
            Completion::IncomingCandidate { peer, attempt_id } => {
                self.release_incoming_candidate(peer, attempt_id)
            }
        }
    }

    fn changed(&self, changed: bool) {
        if changed {
            self.changes
                .send_modify(|version| *version = version.wrapping_add(1));
        }
    }

    // Observations. A returned handle never authorizes a later write.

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
    /// `claim_terminal`, a candidate found here also owes the call's end if it aborts,
    /// which is decided in the same turn, so the caller can leave the call to it.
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

    // Outbound status generations.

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

    // Direct attempts and availability.

    pub(crate) fn begin_direct_attempt(&mut self, peer: PublicKey) -> u64 {
        let (id, changed) = self.availability.begin_direct_attempt(peer);
        self.changed(changed.0);
        id
    }

    pub(crate) fn complete_direct_attempt(&mut self, peer: PublicKey, attempt_id: u64) {
        let changed = self.availability.complete_direct_attempt(peer, attempt_id);
        self.changed(changed.0);
    }

    pub(crate) fn is_current_direct_attempt(&self, peer: PublicKey, attempt_id: u64) -> bool {
        self.availability
            .is_current_direct_attempt(peer, attempt_id)
    }

    /// Counts an inbound connection against the peer's live attempt until the
    /// returned lease drops.
    pub(crate) fn hand_off_incoming_candidate(
        &mut self,
        peer: PublicKey,
    ) -> Option<IncomingCandidateLease> {
        let attempt_id = self.availability.hand_off_incoming_candidate(peer)?;
        self.changed(true);
        let (held, released) = oneshot::channel::<()>();
        self.completions.push(Box::pin(async move {
            _ = released.await;
            Completion::IncomingCandidate { peer, attempt_id }
        }));
        Some(IncomingCandidateLease { _held: held })
    }

    pub(crate) fn release_incoming_candidate(&mut self, peer: PublicKey, attempt_id: u64) {
        let changed = self
            .availability
            .release_incoming_candidate(peer, attempt_id);
        self.changed(changed.0);
    }

    // Publication, promotion and retirement.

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
            match self.candidates.try_install(peer, predecessor.id) {
                Some(candidate) => {
                    // A pending outgoing call may be waiting for this candidate.
                    self.changed(true);
                    Admission::Deferred {
                        predecessor,
                        candidate,
                    }
                }
                None => Admission::KeptExisting { predecessor },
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

    /// Restores a room predecessor after its replacement aborted admission,
    /// only while the predecessor is viable and the replacement still owns
    /// the entry.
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

    /// Retires a finished session. While a deferred candidate behind it is
    /// unresolved, the caller waits and retries with that resolution's ID.
    /// A session still current when it retires owns its connection, which the
    /// caller closes.
    pub(crate) fn retire(
        &mut self,
        peer: PublicKey,
        session_id: Uuid,
        awaited: Option<Uuid>,
    ) -> Result<Retirement> {
        if self.relation(peer, session_id) != SessionRelation::Current {
            return Ok(Retirement::Done {
                still_current: false,
                pending_call_ended: false,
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

        // A parked accept prompt owns the pending generation until the caller's
        // replacement adopts it or the park expires, unless the candidate gave up.
        let pending_call_ended = (aborted_with_terminal || !self.prompts.holds(peer))
            && self.call_slot.end_unanswered(Some(peer))?;
        self.sessions.remove(&peer);
        // A start may be waiting for this session to go.
        self.changed(true);
        self.audio.reset_peer_output_volume(&peer)?;
        Ok(Retirement::Done {
            still_current: true,
            pending_call_ended,
        })
    }

    /// Retires a deleted contact in one turn: removes its session, releases its
    /// pending call, and clears its candidate, parked prompt, prompt pause, withdrawn
    /// and received offers, and direct attempt. Every other peer is
    /// untouched.
    pub(crate) fn stop_peer(&mut self, peer: PublicKey) -> Detached {
        let removed = self.sessions.remove(&peer);
        let call_ended = self.end_unanswered(Some(peer));
        self.candidates.cancel_peer(peer);
        self.prompts.cancel_peer(peer);
        self.prompts.lift_limit(peer);
        self.withdrawn.clear_peer(peer);
        self.held_calls.end_peer(peer);
        self.incoming_offers.clear_peer(peer);
        self.call_slot.withdraw_acceptance(peer, None);
        let changed = self.availability.terminalize(peer);
        self.changed(removed.is_some() || changed.0);
        Detached {
            sessions: removed.into_iter().collect(),
            call_ended,
        }
    }

    fn end_unanswered(&self, peer: Option<PublicKey>) -> bool {
        self.call_slot.end_unanswered(peer).unwrap_or_else(|error| {
            warn!(event = "pending_call_release_failed", %error);
            false
        })
    }

    /// Detaches and signals every session, cancels parked prompts and
    /// candidates, terminalizes attempts and clears any pending direct call.
    /// Active, room, test and switch owners keep their leases. The caller
    /// finishes each returned session's asynchronous teardown.
    pub(crate) fn drain(&mut self) -> Detached {
        self.draining = true;
        let sessions: Vec<_> = self.sessions.drain().map(|(_, session)| session).collect();
        for session in &sessions {
            session.stop_session.cancel();
        }
        self.candidates.cancel_all();
        self.prompts.cancel_all();
        self.withdrawn.clear_all();
        self.held_calls.end_all();
        self.incoming_offers.clear_all();
        let call_ended = self.end_unanswered(None);
        self.outbound.clear();
        let changed = self.availability.terminalize_all();
        self.changed(changed.0 || !sessions.is_empty());
        Detached {
            sessions,
            call_ended,
        }
    }

    // Pending direct-call ownership.

    pub(crate) fn reserve_outgoing(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        stopped: bool,
    ) -> Result<OutgoingSlotDecision> {
        if stopped {
            return Ok(OutgoingSlotDecision::SessionStopped);
        }
        if self.relation(peer, session_id) != SessionRelation::Current {
            return Ok(OutgoingSlotDecision::StaleSession);
        }
        Ok(
            match PendingDirectCallSlot::try_acquire_outgoing(&self.call_slot, peer)? {
                Some(slot) => OutgoingSlotDecision::Acquired(slot),
                None => OutgoingSlotDecision::Busy,
            },
        )
    }

    /// Claims the slot for an incoming offer. A held call resumes, and an offer the
    /// user accepted on a session this one replaced carries that answer, in the same
    /// turn, so neither can change between the claim and the answer.
    pub(crate) fn reserve_incoming(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        offer_id: u64,
    ) -> Result<IncomingReservation> {
        match self.relation(peer, session_id) {
            SessionRelation::Current => {}
            relation => {
                return Ok(IncomingReservation::Stale {
                    absent: relation == SessionRelation::Absent,
                });
            }
        }
        // The frontend still shows a held call, so only an offer that needs no prompt
        // may take it over.
        let accepted = self
            .call_slot
            .can_carry_acceptance(peer, offer_id, session_id)?;
        let resumed = if accepted {
            self.held_calls.resume(peer, offer_id)?
        } else {
            None
        };
        let slot = match resumed {
            Some(pending) => Some(PendingDirectCallSlot::resumed(&self.call_slot, pending)),
            // The same holds for an accepted call that is still connecting on the session
            // this one replaced.
            None if !accepted && self.call_slot.is_accepted_from(peer)? => None,
            None => PendingDirectCallSlot::try_acquire_incoming(&self.call_slot, peer)?,
        };
        Ok(match slot {
            Some(slot) => IncomingReservation::Acquired {
                slot,
                accepted: self
                    .call_slot
                    .carry_acceptance(peer, offer_id, session_id)?,
            },
            None => IncomingReservation::Busy(self.call_slot.snapshot()?),
        })
    }

    /// Records that the user accepted `offer_id` on `session_id`, whose negotiation owns
    /// the pending slot `owner`. Without an `owner` the peer's offer crossed the user's
    /// own call, which answers it. Returns `false` when the call is already over,
    /// because the contact was removed or the directory drained.
    pub(crate) fn accept_incoming(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        offer_id: u64,
        owner: Option<CallSlotSnapshot>,
    ) -> Result<bool> {
        if self.relation(peer, session_id) == SessionRelation::Absent {
            return Ok(false);
        }
        let owner = match owner {
            Some(owner) => owner,
            None => self.call_slot.snapshot()?,
        };
        // A withdrawal that arrived first stands.
        let withdrawn = self.incoming_offers.receive(peer, offer_id).is_withdrawn();
        let until = (!withdrawn).then(|| Instant::now() + PARKED_ACCEPT_TRANSFER_TIMEOUT);
        let accepted = self
            .call_slot
            .accept(owner, peer, offer_id, session_id, until)?;
        if accepted {
            self.prompts.lift_limit(peer);
        }
        Ok(accepted)
    }

    /// Activates the pending call with `peer` while `session_id` is current. A session
    /// that was replaced must not, because the replacement may already answer the call.
    pub(crate) fn activate_call(
        &self,
        peer: PublicKey,
        session_id: Uuid,
    ) -> Result<Option<CallSlotSnapshot>> {
        if self.relation(peer, session_id) != SessionRelation::Current {
            return Ok(None);
        }
        self.call_slot.activate_direct_call(peer)
    }

    /// Holds an accepted call whose session `session_id` went away, for the caller to
    /// re-drive. Refuses, and leaves the slot alone, when the acceptance is too old
    /// for a re-drive, a replacement session already carries it or the user hung up.
    pub(crate) fn hold_call(&self, session_id: Uuid, call: HeldCall) -> Result<bool> {
        if !self.is_accepting() {
            return Ok(false);
        }
        match self.call_slot.acceptance(call.peer, call.offer_id)? {
            Some((answering, Some(until))) if answering == session_id && Instant::now() < until => {
                self.held_calls.hold(call, until)
            }
            _ => Ok(false),
        }
    }

    /// Settles an accepted call that did not connect on `session_id`. A call that lost
    /// its session is held if the caller can still re-drive it. Any other ends.
    /// Returns whether the frontend has to hear that it ended.
    pub(crate) fn settle_unconnected(
        &self,
        session_id: Uuid,
        call: HeldCall,
        session_lost: bool,
    ) -> Result<bool> {
        if session_lost && self.hold_call(session_id, call.clone())? {
            return Ok(false);
        }
        self.held_calls.end_unconnected(session_id, &call)
    }

    /// Releases the exact pending generation a negotiation captured, if its
    /// session may still do so, and otherwise leaves the slot with the caller. Returns
    /// whether the caller has to tell the frontend that the call ended.
    pub(crate) fn release_pending(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        pending_slot: &mut Option<PendingDirectCallSlot>,
    ) -> Result<bool> {
        let relation = self.relation(peer, session_id);
        let released = pending_slot.take_if(|slot| match relation {
            SessionRelation::Current => true,
            SessionRelation::Absent => slot.can_release_if_session_absent(),
            SessionRelation::Replaced => false,
        });
        released.map_or(Ok(false), PendingDirectCallSlot::release)
    }

    /// Ends the unanswered call with `peer`, only while `session_id` is current. Returns
    /// whether the caller has to tell the frontend.
    pub(crate) fn end_unanswered_if_current(
        &self,
        peer: PublicKey,
        session_id: Uuid,
    ) -> Result<bool> {
        Ok(self.relation(peer, session_id) == SessionRelation::Current
            && self.call_slot.end_unanswered(Some(peer))?)
    }

    /// Ends the call a session error interrupted, when this session still owns
    /// it, and returns the end the user has to hear. A critical error with a pending outgoing call defers to a candidate
    /// that can still re-drive it.
    pub(crate) fn end_call_on_session_error(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        critical: bool,
        room: bool,
    ) -> Result<Option<SessionErrorEnd>> {
        let snapshot = self.call_slot.snapshot()?;
        let replacement_pending = snapshot.state == CallSlotState::PendingOutgoing
            && critical
            && self
                .candidates
                .claim_terminal_resolution(peer, session_id)
                .is_some();
        if self.relation(peer, session_id) != SessionRelation::Current
            || room
            || snapshot.direct_peer != Some(peer)
        {
            return Ok(None);
        }
        let end = match snapshot.state {
            CallSlotState::ActiveDirect => SessionErrorEnd::Active,
            CallSlotState::PendingOutgoing if critical && !replacement_pending => {
                SessionErrorEnd::PendingOutgoing
            }
            _ => return Ok(None),
        };
        Ok(self.call_slot.end(snapshot)?.then_some(end))
    }

    /// Re-drives the user's pending outgoing call on a replacement session.
    pub(crate) fn rearm_pending_outgoing(
        &self,
        peer: PublicKey,
        session_id: Uuid,
    ) -> Result<Rearm> {
        let snapshot = self.call_slot.snapshot()?;
        if snapshot.state != CallSlotState::PendingOutgoing || snapshot.direct_peer != Some(peer) {
            return Ok(Rearm::NotPending);
        }
        Ok(match self.sessions.get(&peer) {
            Some(session) if session.id == session_id => {
                session.request_start_call(snapshot);
                Rearm::Notified
            }
            _ => Rearm::NotCurrent,
        })
    }

    // Public starts.

    /// Starts a public call in one turn: validates the current session,
    /// acquires or matches the slot, installs the staged input and notifies
    /// the session with the slot generation. Nothing is left to undo, so a
    /// start cannot be displaced between deciding and handing off.
    pub(crate) fn start_call(
        &mut self,
        peer: PublicKey,
        cancelled: bool,
        input: &StagedCallInput,
    ) -> Result<CallStart> {
        if cancelled {
            return Ok(CallStart::Cancelled);
        }
        if !self.is_accepting() {
            return Ok(CallStart::NoSession);
        }
        let Some(session) = self.sessions.get(&peer) else {
            return Ok(if self.availability.is_waiting(peer) {
                CallStart::Wait(self.changes.subscribe())
            } else {
                CallStart::NoSession
            });
        };
        // The session only delivers its last messages now. A candidate behind it takes
        // over, or it retires, and either wakes the start.
        if session.is_finished() {
            return Ok(CallStart::Wait(self.changes.subscribe()));
        }
        let (result, snapshot) = self
            .call_slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, peer)?;
        Ok(match (result, snapshot) {
            (CallSlotAcquireResult::Failed, _) => CallStart::Busy,
            // The user hung up on the call this start matched, and only its end is left.
            (_, Some(ending)) if self.call_slot.is_hung_up(ending) => CallStart::Busy,
            (CallSlotAcquireResult::MatchedPendingOutgoing, _) => CallStart::InProgress,
            (
                CallSlotAcquireResult::Acquired | CallSlotAcquireResult::MatchedPendingIncoming,
                Some(owner),
            ) => {
                self.prompts.lift_limit(peer);
                input.install(&self.call_slot, owner)?;
                session.request_start_call(owner);
                CallStart::Started
            }
            // The slot reports a snapshot for every acquisition and match.
            (_, None) => {
                warn!(event = "start_call_slot_snapshot_missing", peer.id = %peer);
                CallStart::Busy
            }
        })
    }
}

/// A directory that goes away still holding sessions, such as when a turn
/// panics, signals them and their candidates. An established session stops
/// only on `stop_session`, so the iteration's workers could otherwise never
/// join. A normal shutdown drained the sessions already. This runs during
/// unwinding, so it must not panic.
impl Drop for DirectoryState {
    fn drop(&mut self) {
        for session in self.sessions.values() {
            session.stop_session.cancel();
        }
        self.candidates.cancel_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::directory::PromptOffer;
    use crate::internal::session::StartPermitUse;
    use crate::internal::video::VideoSessions;
    use iroh::SecretKey;
    use std::future::Future;
    use tokio::sync::Notify;
    use tokio::sync::mpsc::unbounded_channel;

    const OFFER: u64 = 0x0ff3_0000_0000_0001;

    fn session() -> Arc<SessionState> {
        Arc::new(SessionState::new(VideoSessions::new(
            String::new(),
            unbounded_channel().0,
        )))
    }

    fn directory() -> (DirectoryState, CallSlot) {
        let slot = CallSlot::default();
        let state = DirectoryState::new(slot.clone(), Arc::new(AudioControls::default()));
        (state, slot)
    }

    fn publish(directory: &mut DirectoryState, peer: PublicKey) -> Arc<SessionState> {
        let session = session();
        assert!(matches!(
            directory.admit(peer, &session, true, false),
            Admission::Published { .. }
        ));
        session
    }

    fn defer(
        directory: &mut DirectoryState,
        peer: PublicKey,
    ) -> (Arc<SessionState>, PendingSessionCandidateLease) {
        let session = session();
        match directory.admit(peer, &session, false, false) {
            Admission::Deferred { candidate, .. } => (session, candidate),
            _ => panic!("a losing connection must wait behind the live predecessor"),
        }
    }

    fn incoming(directory: &DirectoryState, peer: PublicKey, id: Uuid) -> PendingDirectCallSlot {
        match directory.reserve_incoming(peer, id, OFFER).unwrap() {
            IncomingReservation::Acquired { slot, .. } => slot,
            _ => panic!("the current session must acquire the idle slot"),
        }
    }

    fn outgoing(directory: &DirectoryState, peer: PublicKey, id: Uuid) -> PendingDirectCallSlot {
        match directory.reserve_outgoing(peer, id, false).unwrap() {
            OutgoingSlotDecision::Acquired(slot) => slot,
            _ => panic!("the current session must acquire the idle slot"),
        }
    }

    fn parked_prompt() -> (crate::internal::runtime::JoinHandle<bool>, Arc<Notify>) {
        let cancel = Arc::new(Notify::new());
        let waiter = Arc::clone(&cancel);
        let handle = tokio::spawn(async move {
            waiter.notified().await;
            false
        });
        (handle, cancel)
    }

    /// Only the peer's current, running session reports where its connection runs, and
    /// none does once the directory drained.
    #[test]
    fn only_the_current_running_session_reports_its_connection() {
        let (mut directory, _slot) = directory();
        let amara = SecretKey::generate().public();
        let bjorn = SecretKey::generate().public();
        let replaced = publish(&mut directory, amara);
        let current = publish(&mut directory, amara);
        let other = publish(&mut directory, bjorn);

        assert!(directory.reports_status(amara, current.id));
        assert!(
            !directory.reports_status(amara, replaced.id),
            "a replaced session no longer speaks for the peer"
        );
        assert!(
            !directory.reports_status(bjorn, current.id),
            "a session speaks for its own peer only"
        );
        assert!(
            !directory.reports_status(SecretKey::generate().public(), current.id),
            "a peer without a session has nothing to report"
        );

        // A finished session only delivers its last messages.
        current.mark_finished();
        assert!(!directory.reports_status(amara, current.id));

        // Told once, a path is not told again until the frontend may show something else
        // for the peer: another status, or another session that then gave way.
        assert!(other.status_unreported());
        assert!(directory.take_status_report(bjorn, other.id));
        assert!(!other.status_unreported());
        directory.status_told(bjorn);
        assert!(other.status_unreported());
        assert!(directory.take_status_report(bjorn, other.id));
        // A request to connect to a contact that is already connected gets its answer.
        assert!(directory.report_session_again(bjorn));
        assert!(other.status_unreported());
        assert!(directory.take_status_report(bjorn, other.id));
        assert!(!directory.report_session_again(SecretKey::generate().public()));
        let restored = Arc::clone(&other);
        publish(&mut directory, bjorn);
        assert!(
            !restored.status_unreported(),
            "a replaced session has nothing to tell"
        );
        assert!(directory.restore_room_predecessor(
            bjorn,
            directory.session(&bjorn).unwrap().id,
            &restored
        ));
        assert!(restored.status_unreported());

        assert!(directory.reports_status(bjorn, other.id));
        directory.drain();
        assert!(
            !directory.reports_status(bjorn, other.id),
            "nothing reports after the drain"
        );
    }

    #[test]
    fn current_session_releases_exactly_its_own_generation() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let current = publish(&mut directory, peer);

        let mut first = Some(outgoing(&directory, peer, current.id));
        let first_owner = slot.snapshot().unwrap();
        assert!(slot.release_if_match(first_owner).unwrap());
        let _second = outgoing(&directory, peer, current.id);
        let second_owner = slot.snapshot().unwrap();
        assert_ne!(first_owner.generation, second_owner.generation);

        assert!(
            !directory
                .release_pending(peer, current.id, &mut first)
                .unwrap(),
            "the call that ended earlier needs no second report"
        );
        assert!(
            first.is_none(),
            "a current session settles its own negotiation"
        );
        assert_eq!(
            slot.snapshot().unwrap(),
            second_owner,
            "a stale completion after the peer reacquired the slot must leave the new generation"
        );
    }

    #[test]
    fn replaced_session_never_releases_its_successors_pending_call() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let predecessor = publish(&mut directory, peer);
        let mut pending = Some(incoming(&directory, peer, predecessor.id));
        let owner = slot.snapshot().unwrap();

        let replacement = publish(&mut directory, peer);
        assert_eq!(
            directory.relation(peer, predecessor.id),
            SessionRelation::Replaced
        );
        assert!(
            !directory
                .release_pending(peer, predecessor.id, &mut pending)
                .unwrap()
        );
        assert!(
            pending.is_some(),
            "the replaced session keeps no release right"
        );
        assert_eq!(slot.snapshot().unwrap(), owner);

        // A hang-up on the old prompt releases only the captured generation, so a
        // newer call for the same peer survives it.
        assert!(slot.release_if_match(owner).unwrap());
        let _newer = incoming(&directory, peer, replacement.id);
        let newer = slot.snapshot().unwrap();
        pending.unwrap().release().unwrap();
        assert_eq!(slot.snapshot().unwrap(), newer);
    }

    #[tokio::test]
    async fn absent_session_releases_incoming_but_not_outgoing_ownership() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let accepted = publish(&mut directory, peer);
        let mut pending = Some(incoming(&directory, peer, accepted.id));
        let owner = slot.snapshot().unwrap();

        // A parked prompt owns the pending generation, so retirement removes the
        // entry and leaves the slot. The accepted negotiation is now absent.
        let (handle, cancel) = parked_prompt();
        directory.prompts.park(
            peer,
            PromptOffer {
                offer_id: 0x0ff3_0000_0000_0001,
                deadline: tokio::time::Instant::now() + crate::internal::HELLO_TIMEOUT,
            },
            Some(owner),
            handle,
            cancel,
            &slot,
        );
        assert!(matches!(
            directory.retire(peer, accepted.id, None).unwrap(),
            Retirement::Done {
                still_current: true,
                ..
            }
        ));
        assert_eq!(slot.snapshot().unwrap(), owner);
        assert_eq!(
            directory.relation(peer, accepted.id),
            SessionRelation::Absent
        );
        directory
            .release_pending(peer, accepted.id, &mut pending)
            .unwrap();
        assert!(pending.is_none());
        assert_eq!(slot.current(), CallSlotState::Idle);

        let caller = publish(&mut directory, peer);
        let mut pending_outgoing = Some(outgoing(&directory, peer, caller.id));
        let outgoing_owner = slot.snapshot().unwrap();
        let (handle, cancel) = parked_prompt();
        directory.prompts.park(
            peer,
            PromptOffer {
                offer_id: 0x0ff3_0000_0000_0001,
                deadline: tokio::time::Instant::now() + crate::internal::HELLO_TIMEOUT,
            },
            Some(outgoing_owner),
            handle,
            cancel,
            &slot,
        );
        let _ = directory.retire(peer, caller.id, None).unwrap();
        assert!(
            !directory
                .release_pending(peer, caller.id, &mut pending_outgoing)
                .unwrap()
        );
        assert!(
            pending_outgoing.is_some(),
            "an outgoing negotiation may release only while its session is current"
        );
        assert_eq!(slot.snapshot().unwrap(), outgoing_owner);
    }

    #[test]
    fn stale_session_neither_acquires_nor_answers_busy() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let stale = publish(&mut directory, peer);
        let replacement = publish(&mut directory, peer);

        assert!(matches!(
            directory.reserve_incoming(peer, stale.id, OFFER).unwrap(),
            IncomingReservation::Stale { absent: false }
        ));
        assert!(matches!(
            directory.reserve_outgoing(peer, stale.id, false).unwrap(),
            OutgoingSlotDecision::StaleSession
        ));
        assert_eq!(slot.current(), CallSlotState::Idle);

        assert_eq!(directory.stop_peer(peer).sessions[0].id, replacement.id);
        assert!(matches!(
            directory.reserve_incoming(peer, stale.id, OFFER).unwrap(),
            IncomingReservation::Stale { absent: true }
        ));
        assert!(matches!(
            directory.reserve_outgoing(peer, stale.id, true).unwrap(),
            OutgoingSlotDecision::SessionStopped
        ));
    }

    #[test]
    fn displaced_start_is_left_to_the_replacement_to_redrive() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let predecessor = publish(&mut directory, peer);

        assert!(matches!(start(&mut directory, peer), CallStart::Started));
        let owner = slot.snapshot().unwrap();

        let replacement = publish(&mut directory, peer);
        assert!(matches!(
            directory
                .reserve_outgoing(peer, predecessor.id, false)
                .unwrap(),
            OutgoingSlotDecision::StaleSession
        ));
        assert_eq!(
            directory.relation(peer, predecessor.id),
            SessionRelation::Replaced
        );
        assert_eq!(
            directory
                .rearm_pending_outgoing(peer, predecessor.id)
                .unwrap(),
            Rearm::NotCurrent
        );
        assert_eq!(
            directory
                .rearm_pending_outgoing(peer, replacement.id)
                .unwrap(),
            Rearm::Notified
        );
        assert!(
            permit_ready(&replacement, &slot, StartPermitUse::Dial),
            "the re-drive carries the pending generation"
        );
        assert_eq!(slot.snapshot().unwrap(), owner);
    }

    fn start(directory: &mut DirectoryState, peer: PublicKey) -> CallStart {
        directory
            .start_call(peer, false, &StagedCallInput::default())
            .unwrap()
    }

    /// Whether `session` holds a start permit it would act on for `purpose`.
    /// A stale permit is consumed and discarded by the check.
    fn permit_ready(session: &SessionState, slot: &CallSlot, purpose: StartPermitUse) -> bool {
        let mut requested = std::pin::pin!(session.start_call_requested(slot, purpose));
        requested
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
            .is_ready()
    }

    #[test]
    fn start_on_an_idle_slot_acquires_and_notifies_the_session_with_its_generation() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let bystander = publish(&mut directory, SecretKey::generate().public());
        let session = publish(&mut directory, peer);

        assert!(matches!(start(&mut directory, peer), CallStart::Started));
        let owner = slot.snapshot().unwrap();
        assert_eq!(owner.state, CallSlotState::PendingOutgoing);
        assert_eq!(owner.direct_peer, Some(peer));
        assert!(
            permit_ready(&session, &slot, StartPermitUse::Dial),
            "the turn that acquired the slot must notify the current session"
        );
        assert!(
            !permit_ready(&bystander, &slot, StartPermitUse::Dial),
            "only the called peer's session is notified"
        );

        // A permit outlives its call only as a stale one.
        assert!(matches!(start(&mut directory, peer), CallStart::InProgress));
        assert!(slot.release_if_match(owner).unwrap());
        session.request_start_call(owner);
        assert!(
            !permit_ready(&session, &slot, StartPermitUse::Dial),
            "a permit whose generation no longer holds the slot must be discarded"
        );
        assert!(matches!(start(&mut directory, peer), CallStart::Started));
        assert!(
            permit_ready(&session, &slot, StartPermitUse::Dial),
            "discarding the stale permit must not swallow the next start"
        );
        assert_eq!(slot.snapshot().unwrap().generation, owner.generation + 1);
    }

    #[test]
    fn start_matching_pending_outgoing_reports_in_progress_without_a_second_permit() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let session = publish(&mut directory, peer);
        let _dial = outgoing(&directory, peer, session.id);
        let negotiating = slot.snapshot().unwrap();

        assert!(matches!(start(&mut directory, peer), CallStart::InProgress));
        assert_eq!(slot.snapshot().unwrap(), negotiating);
        assert!(
            !permit_ready(&session, &slot, StartPermitUse::Dial),
            "a negotiation already owns the call, so nothing may start a second one"
        );
    }

    #[test]
    fn start_matching_a_pending_offer_answers_only_that_offer() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let session = publish(&mut directory, peer);
        let _offer = incoming(&directory, peer, session.id);
        let offer = slot.snapshot().unwrap();

        assert!(matches!(start(&mut directory, peer), CallStart::Started));
        assert_eq!(
            slot.snapshot().unwrap(),
            offer,
            "matching the offer keeps its generation"
        );
        assert!(
            !permit_ready(&session, &slot, StartPermitUse::Dial),
            "the idle loop must not dial on a permit meant for the offer"
        );

        // The answer the start gave outlives the offer only as a stale permit:
        // it must not answer a later offer from the same peer.
        assert!(matches!(start(&mut directory, peer), CallStart::Started));
        assert!(slot.release_if_match(offer).unwrap());
        let _later = incoming(&directory, peer, session.id);
        assert!(
            !permit_ready(&session, &slot, StartPermitUse::Accept),
            "a start for an earlier offer must not answer a later one"
        );
        assert!(matches!(start(&mut directory, peer), CallStart::Started));
        assert!(permit_ready(&session, &slot, StartPermitUse::Accept));
    }

    #[test]
    fn start_without_a_session_or_slot_changes_nothing() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        assert!(matches!(start(&mut directory, peer), CallStart::NoSession));
        assert_eq!(slot.current(), CallSlotState::Idle);

        let session = publish(&mut directory, peer);
        assert!(matches!(
            directory
                .start_call(peer, true, &StagedCallInput::default())
                .unwrap(),
            CallStart::Cancelled
        ));
        assert_eq!(slot.current(), CallSlotState::Idle);
        assert!(!permit_ready(&session, &slot, StartPermitUse::Dial));

        let other = SecretKey::generate().public();
        publish(&mut directory, other);
        assert!(matches!(start(&mut directory, other), CallStart::Started));
        let busy = slot.snapshot().unwrap();
        assert!(matches!(start(&mut directory, peer), CallStart::Busy));
        assert_eq!(slot.snapshot().unwrap(), busy);
        assert!(!permit_ready(&session, &slot, StartPermitUse::Dial));
    }

    #[test]
    fn start_on_a_drained_or_closed_directory_reports_no_session() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let session = publish(&mut directory, peer);
        directory.drain();
        assert!(matches!(start(&mut directory, peer), CallStart::NoSession));
        assert_eq!(slot.current(), CallSlotState::Idle);
        assert!(!permit_ready(&session, &slot, StartPermitUse::Dial));

        let (mut directory, slot) = self::directory();
        let session = publish(&mut directory, peer);
        directory.close();
        assert!(matches!(start(&mut directory, peer), CallStart::NoSession));
        assert_eq!(slot.current(), CallSlotState::Idle);
        assert!(!permit_ready(&session, &slot, StartPermitUse::Dial));
    }

    #[test]
    fn waiting_start_is_woken_by_publication() {
        let (mut directory, _slot) = directory();
        let peer = SecretKey::generate().public();
        assert!(matches!(start(&mut directory, peer), CallStart::NoSession));
        directory.begin_direct_attempt(peer);
        let CallStart::Wait(changes) = start(&mut directory, peer) else {
            panic!("a live direct attempt can still publish a session");
        };
        assert!(!changes.has_changed().unwrap());
        publish(&mut directory, peer);
        assert!(changes.has_changed().unwrap());
        assert!(matches!(start(&mut directory, peer), CallStart::Started));
    }

    #[test]
    fn a_start_waits_for_a_finished_session_to_be_replaced_or_to_go() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let finished = publish(&mut directory, peer);
        let (candidate, lease) = defer(&mut directory, peer);
        finished.mark_finished();
        let CallStart::Wait(changes) = start(&mut directory, peer) else {
            panic!("a finished session cannot place a call, and the candidate can soon");
        };
        assert_eq!(slot.current(), CallSlotState::Idle);
        assert!(directory.promote(peer, &candidate, finished.id, lease.id()));
        assert!(changes.has_changed().unwrap());
        assert!(matches!(start(&mut directory, peer), CallStart::Started));
        assert!(permit_ready(&candidate, &slot, StartPermitUse::Dial));
        slot.release().unwrap();

        candidate.mark_finished();
        let CallStart::Wait(changes) = start(&mut directory, peer) else {
            panic!("the session has not retired yet");
        };
        drop(lease);
        directory.retire(peer, candidate.id, None).unwrap();
        assert!(changes.has_changed().unwrap());
        assert!(matches!(start(&mut directory, peer), CallStart::NoSession));
    }

    /// The session's loop had ended, and it had not marked itself finished yet.
    #[test]
    fn retirement_reports_a_call_the_session_never_placed() {
        for hung_up in [false, true] {
            let (mut directory, slot) = directory();
            let peer = SecretKey::generate().public();
            let session = publish(&mut directory, peer);
            assert!(matches!(start(&mut directory, peer), CallStart::Started));
            if hung_up {
                slot.hang_up(slot.snapshot().unwrap()).unwrap();
            }

            let retirement = directory.retire(peer, session.id, None).unwrap();

            assert!(matches!(
                retirement,
                Retirement::Done { still_current: true, pending_call_ended } if pending_call_ended != hung_up
            ));
            assert_eq!(slot.current(), CallSlotState::Idle);
        }
    }

    #[test]
    fn candidate_promotes_only_behind_its_current_predecessor() {
        let (mut directory, _slot) = directory();
        let peer = SecretKey::generate().public();
        let predecessor = publish(&mut directory, peer);
        let (superseded, superseded_lease) = defer(&mut directory, peer);
        let (candidate, lease) = defer(&mut directory, peer);
        assert!(
            !directory.promote(peer, &superseded, predecessor.id, superseded_lease.id()),
            "a newer connection supersedes the parked candidate"
        );
        assert!(directory.promote(peer, &candidate, predecessor.id, lease.id()));
        assert_eq!(
            directory.relation(peer, candidate.id),
            SessionRelation::Current
        );

        let (late, late_lease) = defer(&mut directory, peer);
        let third = publish(&mut directory, peer);
        assert!(
            !directory.promote(peer, &late, candidate.id, late_lease.id()),
            "a third winner replaced the predecessor"
        );
        assert_eq!(directory.relation(peer, third.id), SessionRelation::Current);
    }

    #[test]
    fn room_predecessor_is_restored_only_while_its_replacement_is_current() {
        let (mut directory, _slot) = directory();
        let peer = SecretKey::generate().public();
        let predecessor = publish(&mut directory, peer);
        let replacement = publish(&mut directory, peer);
        assert!(directory.restore_room_predecessor(peer, replacement.id, &predecessor));
        assert_eq!(
            directory.relation(peer, predecessor.id),
            SessionRelation::Current
        );

        let replacement = publish(&mut directory, peer);
        let third = publish(&mut directory, peer);
        assert!(!directory.restore_room_predecessor(peer, replacement.id, &predecessor));
        assert_eq!(directory.relation(peer, third.id), SessionRelation::Current);

        let replacement = publish(&mut directory, peer);
        let finished = third;
        finished.mark_finished();
        assert!(!directory.restore_room_predecessor(peer, replacement.id, &finished));
    }

    /// The replacement may already answer the same pending call.
    #[test]
    fn a_replaced_session_cannot_activate_the_pending_call() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let predecessor = publish(&mut directory, peer);
        let _pending = incoming(&directory, peer, predecessor.id);
        let owner = slot.snapshot().unwrap();
        let replacement = publish(&mut directory, peer);

        assert_eq!(directory.activate_call(peer, predecessor.id).unwrap(), None);
        assert_eq!(slot.snapshot().unwrap(), owner);
        let active = directory
            .activate_call(peer, replacement.id)
            .unwrap()
            .expect("the current session activates its call");
        assert_eq!(active.state, CallSlotState::ActiveDirect);
        assert_eq!(active.generation, owner.generation);
    }

    #[test]
    fn a_removed_contact_starts_without_its_prompt_pause() {
        let (mut directory, _slot) = directory();
        let peer = SecretKey::generate().public();
        let other = SecretKey::generate().public();
        for declined in [peer, other] {
            assert!(directory.prompts.may_open(declined));
            directory.prompts.declined(declined);
            assert!(!directory.prompts.may_open(declined));
        }

        directory.stop_peer(peer);

        assert!(directory.prompts.may_open(peer));
        assert!(!directory.prompts.may_open(other));
    }

    #[tokio::test]
    async fn retirement_waits_for_an_aborted_candidate_and_ends_its_call_once() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let predecessor = publish(&mut directory, peer);
        let _pending = outgoing(&directory, peer, predecessor.id);
        let (_candidate, lease) = defer(&mut directory, peer);
        assert!(matches!(
            directory.replacement_for(peer, predecessor.id, true),
            Replacement::Candidate
        ));

        let Retirement::WaitForCandidate(resolution) =
            directory.retire(peer, predecessor.id, None).unwrap()
        else {
            panic!("the predecessor must wait for its candidate");
        };
        drop(lease);
        resolution.completed().await;
        assert!(matches!(
            directory
                .retire(peer, predecessor.id, Some(resolution.id()))
                .unwrap(),
            Retirement::Done {
                still_current: true,
                pending_call_ended: true
            }
        ));
        assert_eq!(slot.current(), CallSlotState::Idle);
        assert!(matches!(
            directory.retire(peer, predecessor.id, None).unwrap(),
            Retirement::Done {
                still_current: false,
                pending_call_ended: false
            }
        ));
    }

    #[test]
    fn stale_retirement_leaves_the_replacement_untouched() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let stale = publish(&mut directory, peer);
        let replacement = publish(&mut directory, peer);
        let _pending = incoming(&directory, peer, replacement.id);
        let owner = slot.snapshot().unwrap();

        assert!(matches!(
            directory.retire(peer, stale.id, None).unwrap(),
            Retirement::Done {
                still_current: false,
                pending_call_ended: false
            }
        ));
        assert_eq!(slot.snapshot().unwrap(), owner);
        assert_eq!(
            directory.relation(peer, replacement.id),
            SessionRelation::Current
        );
    }

    #[tokio::test]
    async fn drain_signals_sessions_wakes_predecessors_and_clears_pending_ownership() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let other = SecretKey::generate().public();
        let predecessor = publish(&mut directory, peer);
        let bystander = publish(&mut directory, other);
        let (_candidate, lease) = defer(&mut directory, peer);
        let resolution = match directory.retire(peer, predecessor.id, None).unwrap() {
            Retirement::WaitForCandidate(resolution) => resolution,
            _ => panic!("the predecessor must wait for its candidate"),
        };
        let _pending = outgoing(&directory, peer, predecessor.id);
        directory.begin_direct_attempt(other);

        let drained = directory.drain();
        assert_eq!(drained.sessions.len(), 2);
        assert!(drained.call_ended, "the user hears that the call is over");
        assert!(predecessor.stop_session.is_cancelled());
        assert!(bystander.stop_session.is_cancelled());
        assert_eq!(slot.current(), CallSlotState::Idle);
        assert!(directory.candidates.is_cancelled(peer, lease.id()));
        // The waiting predecessor wakes without the lease being dropped.
        resolution.completed().await;
        assert!(matches!(
            directory
                .retire(peer, predecessor.id, Some(resolution.id()))
                .unwrap(),
            Retirement::Done {
                still_current: false,
                ..
            }
        ));
        assert!(matches!(start(&mut directory, other), CallStart::NoSession));

        let active = slot
            .try_acquire(CallSlotState::ActiveDirect, Some(peer))
            .unwrap();
        assert!(active);
        directory.drain();
        assert_eq!(
            slot.current(),
            CallSlotState::ActiveDirect,
            "the active call's controller keeps its own lease"
        );
    }

    /// The user hung up during the wait for a replacement session.
    #[test]
    fn a_session_error_does_not_report_a_call_the_user_hung_up_on() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let session = publish(&mut directory, peer);
        let _pending = outgoing(&directory, peer, session.id);
        slot.hang_up(slot.snapshot().unwrap()).unwrap();

        let end = directory
            .end_call_on_session_error(peer, session.id, true, false)
            .unwrap();

        assert_eq!(end, None);
        assert_eq!(slot.current(), CallSlotState::Idle);
    }

    #[test]
    fn a_start_is_refused_while_the_call_it_matches_is_ending() {
        for dialed in [true, false] {
            let (mut directory, slot) = directory();
            let peer = SecretKey::generate().public();
            let session = publish(&mut directory, peer);
            let mut pending = Some(if dialed {
                outgoing(&directory, peer, session.id)
            } else {
                incoming(&directory, peer, session.id)
            });
            slot.hang_up(slot.snapshot().unwrap()).unwrap();

            assert!(matches!(start(&mut directory, peer), CallStart::Busy));
            directory
                .release_pending(peer, session.id, &mut pending)
                .unwrap();
            assert!(matches!(start(&mut directory, peer), CallStart::Started));
        }
    }

    /// The peer's offer crossed the user's own call, which answered it.
    #[test]
    fn the_answer_to_a_crossed_offer_ends_with_the_users_own_call() {
        for hung_up in [false, true] {
            let (mut directory, slot) = directory();
            let peer = SecretKey::generate().public();
            let session = publish(&mut directory, peer);
            assert!(matches!(start(&mut directory, peer), CallStart::Started));
            let _crossed = incoming(&directory, peer, session.id);
            assert!(
                directory
                    .accept_incoming(peer, session.id, OFFER, None)
                    .unwrap()
            );
            let replacement = publish(&mut directory, peer);
            if hung_up {
                assert!(slot.release_if_match(slot.snapshot().unwrap()).unwrap());
            }

            let IncomingReservation::Acquired { accepted, .. } = directory
                .reserve_incoming(peer, replacement.id, OFFER)
                .unwrap()
            else {
                panic!("the slot is free or holds the user's call to this peer");
            };

            assert_eq!(accepted, !hung_up);
        }
    }

    #[test]
    fn session_error_defers_a_pending_call_to_a_candidate_that_can_redrive_it() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let session = publish(&mut directory, peer);
        let _pending = outgoing(&directory, peer, session.id);
        let (_candidate, lease) = defer(&mut directory, peer);
        assert_eq!(
            directory
                .end_call_on_session_error(peer, session.id, true, false)
                .unwrap(),
            None
        );
        assert_eq!(slot.current(), CallSlotState::PendingOutgoing);

        drop(lease);
        let stale = session;
        let session = publish(&mut directory, peer);
        assert_eq!(
            directory
                .end_call_on_session_error(peer, stale.id, true, false)
                .unwrap(),
            None,
            "a replaced session never ends its successor's call"
        );
        assert_eq!(
            directory
                .end_call_on_session_error(peer, session.id, true, false)
                .unwrap(),
            Some(SessionErrorEnd::PendingOutgoing)
        );
        assert_eq!(slot.current(), CallSlotState::Idle);
    }
}
