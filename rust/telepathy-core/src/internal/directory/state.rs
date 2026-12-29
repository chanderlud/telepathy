//! The directory's private state and its synchronous transitions. A decision that reads
//! the current session for a peer and then changes ownership happens in one call here.
//! Callers run the returned effects afterwards.
use super::availability::{Availability, IncomingCandidateLease};
use super::candidates::{
    PendingSessionCandidateLease, PendingSessionCandidateRegistry,
    PendingSessionCandidateResolution, PendingSessionCandidateResolutionOutcome,
};
use super::continuity::{InFlightDial, InFlightDials, IncomingOffers, WithdrawnOffers};
use crate::internal::Result;
use crate::internal::call::slot::{
    Activation, CallId, CallSlot, EndNotice, IncomingClaim, PromptOffer, StartedCall,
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
use uuid::Uuid;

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
}

/// One step of retiring a finished session.
pub(crate) enum Retirement {
    /// A deferred candidate behind this session has not resolved yet.
    WaitForCandidate(PendingSessionCandidateResolution),
    Done {
        still_current: bool,
    },
}

/// Slot decision for an incoming direct `Hello`.
pub(crate) enum IncomingReservation {
    /// This session is not current. `absent` means no session replaced it.
    Stale {
        absent: bool,
    },
    Claimed(IncomingClaim),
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
    InProgress(CallId),
    /// The start placed the call, which the current session was told to offer, or
    /// accepted the peer's offer. The user ends the call with `end_call`.
    Started(CallId),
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
    Dial { peer: PublicKey, attempt_id: u64 },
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
    pub(super) withdrawn: WithdrawnOffers,
    pub(super) incoming_offers: IncomingOffers,
    pub(super) dials: InFlightDials,
    /// Set by the drain: cleanup continues, new admissions and starts do not.
    draining: bool,
    closed: bool,
    pub(super) completions: FuturesUnordered<BoxFuture<'static, Completion>>,
}

impl DirectoryState {
    pub(crate) fn new(call_slot: CallSlot, audio: Arc<AudioControls>) -> Self {
        Self {
            call_slot,
            audio,
            sessions: HashMap::new(),
            outbound: HashMap::new(),
            availability: Availability::default(),
            changes: watch::channel(0).0,
            candidates: Default::default(),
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
            Completion::Dial { peer, attempt_id } => self.complete_direct_attempt(peer, attempt_id),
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

    /// Marks the dial of `attempt_id` as connecting. The attempt ends with the marker, so a
    /// start that the user makes once the dial's outcome shows gets a dial of its own.
    pub(crate) fn begin_dial(&mut self, peer: PublicKey, attempt_id: u64) -> InFlightDial {
        let (held, landed) = oneshot::channel::<()>();
        self.completions.push(Box::pin(async move {
            _ = landed.await;
            Completion::Dial { peer, attempt_id }
        }));
        self.dials.begin(peer, held)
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

    // Pending direct-call ownership.

    /// Whether `session_id` may place the user's call `id` now.
    pub(crate) fn may_place(&self, peer: PublicKey, session_id: Uuid, id: CallId) -> bool {
        self.relation(peer, session_id) == SessionRelation::Current && self.call_slot.is_dialing(id)
    }

    /// Claims the slot for an incoming offer (see [`CallSlot::claim_incoming`]), only while
    /// `session_id` is current.
    pub(crate) fn reserve_incoming(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        offer: PromptOffer,
        ringtone: Option<Vec<u8>>,
    ) -> IncomingReservation {
        match self.relation(peer, session_id) {
            SessionRelation::Current => {
                IncomingReservation::Claimed(self.call_slot.claim_incoming(
                    peer,
                    offer,
                    session_id,
                    &self.incoming_offers,
                    ringtone,
                ))
            }
            relation => IncomingReservation::Stale {
                absent: relation == SessionRelation::Absent,
            },
        }
    }

    /// Ends the call `id` if it still rings after its negotiation on `session_id` failed. A
    /// session that was replaced leaves it to its successor.
    pub(crate) fn end_ringing(&self, peer: PublicKey, session_id: Uuid, id: CallId) {
        if self.relation(peer, session_id) != SessionRelation::Replaced {
            self.call_slot.end_ringing(peer, Some(id));
        }
    }

    /// Activates the pending call `id` (see [`CallSlot::activate`]) only on the current
    /// session, because a replacement may already answer the call.
    pub(crate) fn activate_call(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        id: CallId,
        answered: Option<u64>,
    ) -> Activation {
        if self.relation(peer, session_id) != SessionRelation::Current {
            return Activation::CallOver;
        }
        self.call_slot
            .activate(id, session_id, answered, &self.incoming_offers)
    }

    /// Settles the call `id` that a negotiation on `session_id` gives up (see
    /// [`CallSlot::settle`]). A replaced session leaves the user's own call to its successor.
    pub(crate) fn settle(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        id: CallId,
        session_lost: bool,
        notice: EndNotice,
    ) {
        let replaced = self.relation(peer, session_id) == SessionRelation::Replaced;
        if !(replaced && self.call_slot.is_dialing(id)) {
            self.call_slot.settle(id, session_id, session_lost, notice);
        }
    }

    /// Ends the user's pending call when a critical error ends its session, unless a
    /// candidate can still re-drive it. An active call is left to its controller.
    pub(crate) fn end_call_on_session_error(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        notice: EndNotice,
    ) {
        if self.call_slot.own_call(peer).is_some()
            && self
                .candidates
                .claim_terminal_resolution(peer, session_id)
                .is_none()
            && self.relation(peer, session_id) == SessionRelation::Current
        {
            self.call_slot.end_own_call(peer, notice);
        }
    }

    /// Re-drives the user's pending outgoing call on a replacement session.
    pub(crate) fn rearm_pending_outgoing(&self, peer: PublicKey, session_id: Uuid) -> Rearm {
        let Some(call) = self.call_slot.own_call(peer) else {
            return Rearm::NotPending;
        };
        match self.sessions.get(&peer) {
            Some(session) if session.id == session_id => {
                session.request_start_call(call);
                Rearm::Notified
            }
            _ => Rearm::NotCurrent,
        }
    }

    // Public starts.

    /// Starts a public call in one turn, so that nothing displaces it between taking the
    /// slot and notifying the session.
    pub(crate) fn start_call(
        &mut self,
        peer: PublicKey,
        cancelled: bool,
        input: &StagedCallInput,
    ) -> CallStart {
        if cancelled {
            return CallStart::Cancelled;
        }
        if !self.is_accepting() {
            return CallStart::NoSession;
        }
        let Some(session) = self.sessions.get(&peer) else {
            return if self.availability.is_waiting(peer) {
                CallStart::Wait(self.changes.subscribe())
            } else {
                CallStart::NoSession
            };
        };
        // The session only delivers its last messages now. A candidate behind it takes
        // over, or it retires, and either wakes the start.
        if session.is_finished() {
            return CallStart::Wait(self.changes.subscribe());
        }
        match self.call_slot.start(peer) {
            StartedCall::Placed(call) => {
                self.incoming_offers.accepted(peer);
                input.install(&self.call_slot, call);
                session.request_start_call(call);
                CallStart::Started(call)
            }
            StartedCall::Answered(call) => {
                input.install(&self.call_slot, call);
                CallStart::Started(call)
            }
            StartedCall::InProgress(call) => CallStart::InProgress(call),
            StartedCall::Busy => CallStart::Busy,
        }
    }
}

/// A directory that goes away still holding sessions, such as when a turn panics, signals
/// them. An established session stops only on `stop_session`, so the iteration's workers
/// could otherwise never join. The call slot outlives the directory, so a call that waits
/// for a session ends here too. This runs during unwinding, so it must not panic.
impl Drop for DirectoryState {
    fn drop(&mut self) {
        for session in self.sessions.values() {
            session.stop_session.cancel();
        }
        self.candidates.cancel_all();
        self.call_slot.abandon(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::HELLO_TIMEOUT;
    use crate::internal::call::slot::{CallSlotState, PromptOutcome};
    use crate::internal::frontend_events::FrontendEvents;
    use crate::internal::video::VideoSessions;
    use crate::types::CallState;
    use futures_util::FutureExt;
    use iroh::SecretKey;
    use std::future::Future;
    use tokio::sync::mpsc::unbounded_channel;
    use tokio::time::Instant;

    const OFFER: u64 = 0x0ff3_0000_0000_0001;

    /// SESS-02: a re-driven offer takes a held call over with the user's acceptance or
    /// leaves it held, also around the moment the acceptance expires.
    #[tokio::test]
    async fn sess_02_a_held_call_never_resumes_without_its_acceptance() {
        use std::time::Duration;

        const ATTEMPTS: u64 = 40_000;
        // Every attempt spins until its moment, which a busy machine can take long to reach.
        const TIME_BUDGET: Duration = Duration::from_secs(30);
        let started = std::time::Instant::now();
        let (mut carried, mut expired, mut resumed_without_consent) = (0, 0, 0);
        let mut first = None;
        for attempt in 0..ATTEMPTS {
            if started.elapsed() > TIME_BUDGET {
                break;
            }
            let (mut directory, slot) = directory();
            let peer = SecretKey::generate().public();
            let lost = publish(&mut directory, peer);
            // Its negotiation is gone, so accepting the offer holds the call.
            incoming(&directory, peer, lost.id);
            assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
            let replacement = publish(&mut directory, peer);
            assert_eq!(slot.current(), CallSlotState::AwaitingRedrive);
            let until = slot.shorten_acceptance(Duration::from_micros(150));
            let redrive_at = until - Duration::from_nanos(50 * (attempt % 100));
            while Instant::now() < redrive_at {
                std::hint::spin_loop();
            }

            match offer(&directory, peer, replacement.id, OFFER) {
                IncomingReservation::Claimed(IncomingClaim::Accepted(_)) => carried += 1,
                IncomingReservation::Claimed(IncomingClaim::Prompting { .. }) => {
                    resumed_without_consent += 1;
                    first.get_or_insert(slot.current());
                }
                IncomingReservation::Claimed(_) => expired += 1,
                IncomingReservation::Stale { .. } => panic!("the replacement is current"),
            }
            if attempt % 500 == 0 {
                tokio::task::yield_now().await;
            }
        }
        println!(
            "PROBE held call re-driven within 5 us of expiry: {carried} carried, {expired} \
             expired, {resumed_without_consent} resumed without the acceptance; first \
             slot: {first:?}"
        );
        assert_eq!(
            resumed_without_consent, 0,
            "a held call resumed without its acceptance, so the user is asked again"
        );
    }

    fn session() -> Arc<SessionState> {
        Arc::new(SessionState::new(VideoSessions::new(
            String::new(),
            unbounded_channel().0,
        )))
    }

    fn notice() -> EndNotice {
        ("Björk is not available".into(), true)
    }

    fn directory() -> (DirectoryState, CallSlot) {
        directory_heard_by(FrontendEvents::default())
    }

    fn directory_heard_by(events: FrontendEvents) -> (DirectoryState, CallSlot) {
        let slot = CallSlot::new(events);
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

    /// Offers `offer_id` on `session`, with a prompt nobody answers.
    fn offer(
        directory: &DirectoryState,
        peer: PublicKey,
        session: Uuid,
        offer_id: u64,
    ) -> IncomingReservation {
        let offer = PromptOffer {
            offer_id,
            deadline: Instant::now() + HELLO_TIMEOUT,
        };
        directory.reserve_incoming(peer, session, offer, None)
    }

    fn incoming(directory: &DirectoryState, peer: PublicKey, session: Uuid) -> CallId {
        match offer(directory, peer, session, OFFER) {
            IncomingReservation::Claimed(IncomingClaim::Prompting { call, .. }) => call,
            _ => panic!("the current session must ask the user"),
        }
    }

    /// Starts a call and claims it as the session's negotiation does.
    fn outgoing(directory: &mut DirectoryState, peer: PublicKey, session: Uuid) -> CallId {
        assert!(matches!(start(directory, peer), CallStart::Started(_)));
        let call = directory.call_slot.snapshot().id();
        assert!(directory.may_place(peer, session, call));
        call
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

        let first = outgoing(&mut directory, peer, current.id);
        assert!(slot.end(slot.snapshot().id(), None));
        let second = outgoing(&mut directory, peer, current.id);
        let second_owner = slot.snapshot();
        assert_ne!(first, second);

        directory.settle(peer, current.id, first, false, notice());

        assert_eq!(
            slot.snapshot(),
            second_owner,
            "a stale completion after the peer reacquired the slot must leave the new generation"
        );
    }

    #[tokio::test]
    async fn replaced_session_never_releases_its_successors_pending_call() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let predecessor = publish(&mut directory, peer);
        let pending = incoming(&directory, peer, predecessor.id);
        let owner = slot.snapshot();

        let replacement = publish(&mut directory, peer);
        assert_eq!(
            directory.relation(peer, predecessor.id),
            SessionRelation::Replaced
        );
        directory.settle(peer, predecessor.id, pending, false, notice());
        assert_eq!(slot.snapshot(), owner);

        // A hang-up on the old prompt ends only the captured call, so a newer call for the
        // same peer survives it.
        assert!(slot.end(owner.id(), None));
        let _newer = incoming(&directory, peer, replacement.id);
        let newer = slot.snapshot();
        assert!(!slot.end(pending, None));
        assert_eq!(slot.snapshot(), newer);
    }

    /// SESS-08: a start permit, an acceptance and an activation name the call they were
    /// issued for, so none of them reaches a later call with the same peer.
    #[tokio::test]
    async fn nothing_issued_for_an_earlier_call_reaches_the_next_one_with_the_peer() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let session = publish(&mut directory, peer);
        let first = outgoing(&mut directory, peer, session.id);
        let first_owner = slot.snapshot();
        assert!(slot.end(first_owner.id(), None));
        let _second = incoming(&directory, peer, session.id);
        let second_owner = slot.snapshot();

        assert!(!directory.may_place(peer, session.id, first));
        assert_eq!(
            directory.activate_call(peer, session.id, first, None),
            Activation::CallOver
        );
        directory.settle(peer, session.id, first, false, notice());

        assert_eq!(slot.snapshot(), second_owner);
    }

    /// The caller is moving its offer to another session, which may still come.
    #[tokio::test]
    async fn retirement_leaves_a_ringing_call_to_the_callers_next_session() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let session = publish(&mut directory, peer);
        let call = incoming(&directory, peer, session.id);
        let owner = slot.snapshot();

        assert!(matches!(
            directory.retire(peer, session.id, None, notice()).unwrap(),
            Retirement::Done {
                still_current: true
            }
        ));
        assert_eq!(slot.snapshot(), owner);

        // A negotiation that fails once its session is gone has no successor to leave it to.
        assert_eq!(
            directory.relation(peer, session.id),
            SessionRelation::Absent
        );
        directory.end_ringing(peer, session.id, call);
        assert_eq!(slot.current(), CallSlotState::Idle);
    }

    #[test]
    fn stale_session_neither_acquires_nor_answers_busy() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let stale = publish(&mut directory, peer);
        let replacement = publish(&mut directory, peer);

        assert!(matches!(
            offer(&directory, peer, stale.id, OFFER),
            IncomingReservation::Stale { absent: false }
        ));
        assert_eq!(slot.current(), CallSlotState::Idle);

        assert_eq!(directory.stop_peer(peer).unwrap().id, replacement.id);
        assert!(matches!(
            offer(&directory, peer, stale.id, OFFER),
            IncomingReservation::Stale { absent: true }
        ));
    }

    #[test]
    fn displaced_start_is_left_to_the_replacement_to_redrive() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let predecessor = publish(&mut directory, peer);

        assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
        let owner = slot.snapshot();

        let replacement = publish(&mut directory, peer);
        assert!(!directory.may_place(peer, predecessor.id, owner.id()));
        assert_eq!(
            directory.relation(peer, predecessor.id),
            SessionRelation::Replaced
        );
        assert_eq!(
            directory.rearm_pending_outgoing(peer, predecessor.id),
            Rearm::NotCurrent
        );
        assert_eq!(
            directory.rearm_pending_outgoing(peer, replacement.id),
            Rearm::Notified
        );
        assert!(
            permit_ready(&replacement, &slot),
            "the re-drive carries the pending generation"
        );
        assert_eq!(slot.snapshot(), owner);
    }

    fn start(directory: &mut DirectoryState, peer: PublicKey) -> CallStart {
        directory.start_call(peer, false, &StagedCallInput::default())
    }

    /// Whether `session` holds a start permit it would act on.
    /// A stale permit is consumed and discarded by the check.
    fn permit_ready(session: &SessionState, slot: &CallSlot) -> bool {
        let mut requested = std::pin::pin!(session.start_call_requested(slot));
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

        assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
        let owner = slot.snapshot();
        assert_eq!(owner.state, CallSlotState::PendingOutgoing);
        assert_eq!(owner.direct_peer, Some(peer));
        assert!(
            permit_ready(&session, &slot),
            "the turn that acquired the slot must notify the current session"
        );
        assert!(
            !permit_ready(&bystander, &slot),
            "only the called peer's session is notified"
        );

        // A permit outlives its call only as a stale one.
        assert!(matches!(
            start(&mut directory, peer),
            CallStart::InProgress(_)
        ));
        assert!(slot.end(owner.id(), None));
        session.request_start_call(owner.id());
        assert!(
            !permit_ready(&session, &slot),
            "a permit whose generation no longer holds the slot must be discarded"
        );
        assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
        assert!(
            permit_ready(&session, &slot),
            "discarding the stale permit must not swallow the next start"
        );
        assert_eq!(slot.snapshot().generation, owner.generation + 1);
    }

    #[test]
    fn start_matching_pending_outgoing_reports_in_progress_without_a_second_permit() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let session = publish(&mut directory, peer);
        let _dial = outgoing(&mut directory, peer, session.id);
        let negotiating = slot.snapshot();
        assert!(permit_ready(&session, &slot));

        assert!(matches!(
            start(&mut directory, peer),
            CallStart::InProgress(_)
        ));
        assert_eq!(slot.snapshot(), negotiating);
        assert!(
            !permit_ready(&session, &slot),
            "a negotiation already owns the call, so nothing may start a second one"
        );
    }

    #[tokio::test]
    async fn start_matching_a_pending_offer_answers_only_that_offer() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let session = publish(&mut directory, peer);
        let ring = |directory: &DirectoryState| match offer(directory, peer, session.id, OFFER) {
            IncomingReservation::Claimed(IncomingClaim::Prompting { call, outcome, .. }) => {
                (call, outcome)
            }
            _ => panic!("the offer must ask the user"),
        };
        let (call, mut outcome) = ring(&directory);

        assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
        assert_eq!(
            slot.snapshot().id(),
            call,
            "matching the offer keeps its generation"
        );
        assert!(matches!(
            (&mut outcome).now_or_never(),
            Some(Ok(PromptOutcome::Accepted))
        ));
        assert!(
            !permit_ready(&session, &slot),
            "the idle loop must not dial on a start meant for the offer"
        );
        assert!(matches!(
            start(&mut directory, peer),
            CallStart::InProgress(_)
        ));

        assert!(slot.end(slot.snapshot().id(), None));
        let (_, mut later) = ring(&directory);
        assert!(
            (&mut later).now_or_never().is_none(),
            "a start for an earlier offer must not answer a later one"
        );
        assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
        assert!(matches!(
            (&mut later).now_or_never(),
            Some(Ok(PromptOutcome::Accepted))
        ));
    }

    #[test]
    fn start_without_a_session_or_slot_changes_nothing() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        assert!(matches!(start(&mut directory, peer), CallStart::NoSession));
        assert_eq!(slot.current(), CallSlotState::Idle);

        let session = publish(&mut directory, peer);
        assert!(matches!(
            directory.start_call(peer, true, &StagedCallInput::default()),
            CallStart::Cancelled
        ));
        assert_eq!(slot.current(), CallSlotState::Idle);
        assert!(!permit_ready(&session, &slot));

        let other = SecretKey::generate().public();
        publish(&mut directory, other);
        assert!(matches!(
            start(&mut directory, other),
            CallStart::Started(_)
        ));
        let busy = slot.snapshot();
        assert!(matches!(start(&mut directory, peer), CallStart::Busy));
        assert_eq!(slot.snapshot(), busy);
        assert!(!permit_ready(&session, &slot));
    }

    #[test]
    fn start_on_a_drained_or_closed_directory_reports_no_session() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let session = publish(&mut directory, peer);
        directory.drain();
        assert!(matches!(start(&mut directory, peer), CallStart::NoSession));
        assert_eq!(slot.current(), CallSlotState::Idle);
        assert!(!permit_ready(&session, &slot));

        let (mut directory, slot) = self::directory();
        let session = publish(&mut directory, peer);
        directory.close();
        assert!(matches!(start(&mut directory, peer), CallStart::NoSession));
        assert_eq!(slot.current(), CallSlotState::Idle);
        assert!(!permit_ready(&session, &slot));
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
        assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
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
        assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
        assert!(permit_ready(&candidate, &slot));
        slot.release();

        candidate.mark_finished();
        let CallStart::Wait(changes) = start(&mut directory, peer) else {
            panic!("the session has not retired yet");
        };
        drop(lease);
        directory
            .retire(peer, candidate.id, None, notice())
            .unwrap();
        assert!(changes.has_changed().unwrap());
        assert!(matches!(start(&mut directory, peer), CallStart::NoSession));
    }

    /// The session's loop had ended, and it had not marked itself finished yet.
    #[test]
    fn retirement_reports_a_call_the_session_never_placed() {
        for hung_up in [false, true] {
            let (events, mut heard) = FrontendEvents::recorded();
            let (mut directory, slot) = directory_heard_by(events);
            let peer = SecretKey::generate().public();
            let session = publish(&mut directory, peer);
            assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
            if hung_up {
                slot.hang_up(slot.snapshot().id(), |_, _| {});
            }

            let retirement = directory.retire(peer, session.id, None, notice()).unwrap();

            assert!(matches!(
                retirement,
                Retirement::Done {
                    still_current: true
                }
            ));
            assert_eq!(heard.call_states().is_empty(), hung_up);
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
    #[tokio::test]
    async fn a_replaced_session_cannot_activate_the_pending_call() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let predecessor = publish(&mut directory, peer);
        let call = outgoing(&mut directory, peer, predecessor.id);
        let owner = slot.snapshot();
        let replacement = publish(&mut directory, peer);

        assert_eq!(
            directory.activate_call(peer, predecessor.id, call, None),
            Activation::CallOver
        );
        assert_eq!(slot.snapshot(), owner);
        assert_eq!(
            directory.activate_call(peer, replacement.id, call, None),
            Activation::Started
        );
        let active = slot.snapshot();
        assert_eq!(active.state, CallSlotState::ActiveDirect);
        assert_eq!(active.id(), call);
    }

    #[test]
    fn a_removed_contact_starts_without_its_prompt_pause() {
        let (mut directory, _slot) = directory();
        let peer = SecretKey::generate().public();
        let other = SecretKey::generate().public();
        for declined in [peer, other] {
            assert!(directory.incoming_offers.may_prompt(declined));
            directory.incoming_offers.declined(declined, OFFER);
            assert!(!directory.incoming_offers.may_prompt(declined));
        }

        directory.stop_peer(peer);

        assert!(directory.incoming_offers.may_prompt(peer));
        let offer = directory.incoming_offers.receive(peer, OFFER);
        assert_eq!(offer.over(offer.deadline), None);
        assert!(!directory.incoming_offers.may_prompt(other));
    }

    /// An older dial may still report after a newer one began, and a session may end after
    /// its peer was dialed again.
    #[test]
    fn only_the_latest_dial_speaks_for_a_peer_without_a_session() {
        let (mut directory, _slot) = directory();
        let [peer, other] = [(); 2].map(|()| SecretKey::generate().public());
        assert_eq!(directory.outbound_generation(peer), 0);
        assert_eq!(directory.inactive_status(peer, 0), StatusDecision::Emit);
        let older = directory.begin_outbound_attempt(peer);
        let newer = directory.begin_outbound_attempt(peer);
        assert_eq!(directory.outbound_generation(peer), newer);
        assert_eq!(directory.outbound_generation(other), 0);

        for inactive in [false, true] {
            let status = |generation| directory.outbound_status(peer, generation, inactive);
            assert_eq!(status(older), StatusDecision::Stale);
            assert_eq!(status(newer), StatusDecision::Emit);
        }
        assert_eq!(
            directory.inactive_status(peer, older),
            StatusDecision::Stale
        );
        assert_eq!(directory.inactive_status(peer, newer), StatusDecision::Emit);

        publish(&mut directory, peer);
        assert_eq!(
            directory.outbound_status(peer, newer, false),
            StatusDecision::Emit
        );
        for decision in [
            directory.outbound_status(peer, newer, true),
            directory.inactive_status(peer, newer),
        ] {
            assert_eq!(decision, StatusDecision::SuppressedActiveSession);
        }

        directory.drain();
        assert_eq!(
            directory.outbound_status(peer, newer, false),
            StatusDecision::Stale
        );
    }

    #[test]
    fn a_start_that_waits_hears_of_a_removal_and_of_the_drain() {
        for removed in [true, false] {
            let end = |directory: &mut DirectoryState, peer| {
                if removed {
                    directory.stop_peer(peer);
                } else {
                    directory.drain();
                }
            };
            let peer = SecretKey::generate().public();

            // It waits for a dial to publish a session.
            let (mut directory, _slot) = directory();
            directory.begin_direct_attempt(peer);
            let CallStart::Wait(changes) = start(&mut directory, peer) else {
                panic!("the dial can still publish a session");
            };
            end(&mut directory, peer);
            assert!(changes.has_changed().unwrap());

            // It waits for a finished session to be replaced.
            let (mut directory, _slot) = self::directory();
            publish(&mut directory, peer).mark_finished();
            let CallStart::Wait(changes) = start(&mut directory, peer) else {
                panic!("a session that finishes cannot place a call");
            };
            end(&mut directory, peer);
            assert!(changes.has_changed().unwrap());
        }
    }

    #[test]
    fn the_users_own_call_is_settled_by_any_session_but_a_replaced_one() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let replaced = publish(&mut directory, peer);
        let call = outgoing(&mut directory, peer, replaced.id);
        let current = publish(&mut directory, peer);
        directory.settle(peer, replaced.id, call, false, notice());
        assert_eq!(slot.current(), CallSlotState::PendingOutgoing);
        directory.settle(peer, current.id, call, false, notice());
        assert_eq!(slot.current(), CallSlotState::Idle);

        // The session is gone and nothing took its place.
        let call = outgoing(&mut directory, peer, current.id);
        directory.sessions.remove(&peer);
        directory.settle(peer, current.id, call, false, notice());
        assert_eq!(slot.current(), CallSlotState::Idle);
    }

    #[test]
    fn a_joined_room_is_offered_on_the_sessions_of_its_members_only() {
        let (mut directory, _slot) = directory();
        let [member, outsider, absent] = [(); 3].map(|()| SecretKey::generate().public());
        let session = publish(&mut directory, member);
        let other = publish(&mut directory, outsider);

        directory.notify_members(&[absent, member], 7);

        assert_eq!(session.take_room_reconcile_generation(), Some(7));
        assert_eq!(other.take_room_reconcile_generation(), None);
        let mut peers: Vec<_> = directory.sessions().iter().map(|(peer, _)| *peer).collect();
        peers.sort_unstable();
        let mut expected = [member, outsider];
        expected.sort_unstable();
        assert_eq!(peers, expected);
    }

    #[test]
    fn a_removed_contact_takes_its_waiting_connection_with_it() {
        let (mut directory, _slot) = directory();
        let [removed, kept] = [(); 2].map(|()| SecretKey::generate().public());
        let session = publish(&mut directory, removed);
        publish(&mut directory, kept);
        let (candidate, lease) = defer(&mut directory, removed);
        let (_other, other_lease) = defer(&mut directory, kept);
        directory.begin_direct_attempt(removed);

        assert_eq!(directory.stop_peer(removed).unwrap().id, session.id);

        assert!(lease.is_cancelled());
        assert!(!directory.promote(removed, &candidate, session.id, lease.id()));
        assert!(!other_lease.is_cancelled(), "another contact keeps its own");
        assert!(matches!(
            start(&mut directory, removed),
            CallStart::NoSession
        ));
    }

    #[tokio::test]
    async fn retirement_waits_for_an_aborted_candidate_and_ends_its_call_once() {
        let (events, mut heard) = FrontendEvents::recorded();
        let (mut directory, slot) = directory_heard_by(events);
        let peer = SecretKey::generate().public();
        let predecessor = publish(&mut directory, peer);
        let _pending = outgoing(&mut directory, peer, predecessor.id);
        let (_candidate, lease) = defer(&mut directory, peer);
        assert!(matches!(
            directory.replacement_for(peer, predecessor.id, true),
            Replacement::Candidate
        ));

        let Retirement::WaitForCandidate(resolution) = directory
            .retire(peer, predecessor.id, None, notice())
            .unwrap()
        else {
            panic!("the predecessor must wait for its candidate");
        };
        drop(lease);
        resolution.completed().await;
        assert!(matches!(
            directory
                .retire(peer, predecessor.id, Some(resolution.id()), notice())
                .unwrap(),
            Retirement::Done {
                still_current: true
            }
        ));
        assert_eq!(slot.current(), CallSlotState::Idle);
        assert!(matches!(
            directory
                .retire(peer, predecessor.id, None, notice())
                .unwrap(),
            Retirement::Done {
                still_current: false
            }
        ));
        let states = heard.call_states();
        assert!(
            matches!(states[..], [CallState::CallEnded(..)]),
            "{states:?}"
        );
    }

    #[tokio::test]
    async fn stale_retirement_leaves_the_replacement_untouched() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let stale = publish(&mut directory, peer);
        let replacement = publish(&mut directory, peer);
        let _pending = incoming(&directory, peer, replacement.id);
        let owner = slot.snapshot();

        assert!(matches!(
            directory.retire(peer, stale.id, None, notice()).unwrap(),
            Retirement::Done {
                still_current: false
            }
        ));
        assert_eq!(slot.snapshot(), owner);
        assert_eq!(
            directory.relation(peer, replacement.id),
            SessionRelation::Current
        );
    }

    #[tokio::test]
    async fn drain_signals_sessions_wakes_predecessors_and_clears_pending_ownership() {
        let (events, mut heard) = FrontendEvents::recorded();
        let (mut directory, slot) = directory_heard_by(events);
        let peer = SecretKey::generate().public();
        let other = SecretKey::generate().public();
        let predecessor = publish(&mut directory, peer);
        let bystander = publish(&mut directory, other);
        let (_candidate, lease) = defer(&mut directory, peer);
        let resolution = match directory
            .retire(peer, predecessor.id, None, notice())
            .unwrap()
        {
            Retirement::WaitForCandidate(resolution) => resolution,
            _ => panic!("the predecessor must wait for its candidate"),
        };
        let _pending = outgoing(&mut directory, peer, predecessor.id);
        directory.begin_direct_attempt(other);

        let drained = directory.drain();
        assert_eq!(drained.len(), 2);
        assert_eq!(
            heard.call_states().len(),
            1,
            "the user hears that the call is over"
        );
        assert!(predecessor.stop_session.is_cancelled());
        assert!(bystander.stop_session.is_cancelled());
        assert_eq!(slot.current(), CallSlotState::Idle);
        assert!(directory.candidates.is_cancelled(peer, lease.id()));
        // The waiting predecessor wakes without the lease being dropped.
        resolution.completed().await;
        assert!(matches!(
            directory
                .retire(peer, predecessor.id, Some(resolution.id()), notice())
                .unwrap(),
            Retirement::Done {
                still_current: false,
                ..
            }
        ));
        assert!(matches!(start(&mut directory, other), CallStart::NoSession));

        let active = slot.try_acquire(CallSlotState::ActiveDirect, Some(peer));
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
        let (events, mut heard) = FrontendEvents::recorded();
        let (mut directory, slot) = directory_heard_by(events);
        let peer = SecretKey::generate().public();
        let session = publish(&mut directory, peer);
        let _pending = outgoing(&mut directory, peer, session.id);
        slot.hang_up(slot.snapshot().id(), |_, _| {});

        directory.end_call_on_session_error(peer, session.id, notice());

        assert!(heard.call_states().is_empty());
        assert_eq!(slot.current(), CallSlotState::Idle);
    }

    /// The negotiation of the call that was hung up still has to withdraw its offer. It finds
    /// the call gone and leaves the next one alone.
    #[test]
    fn a_hang_up_frees_the_slot_for_the_next_start_at_once() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let session = publish(&mut directory, peer);
        let hung_up = outgoing(&mut directory, peer, session.id);
        slot.hang_up(hung_up, |_, _| {});

        assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
        let next = slot.snapshot();
        assert_ne!(next.id(), hung_up);
        directory.settle(peer, session.id, hung_up, false, notice());

        assert_eq!(slot.snapshot(), next);
        assert!(permit_ready(&session, &slot));
    }

    /// The peer's offer crossed the user's own call on two sessions. The replaced one can
    /// reach its answer last, and takes neither the call nor the consent from the other.
    #[tokio::test]
    async fn only_the_current_session_answers_an_offer_that_crossed_the_users_own_call() {
        let (mut directory, slot) = directory();
        let peer = SecretKey::generate().public();
        let replaced = publish(&mut directory, peer);
        assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
        let call = slot.snapshot().id();
        let current = publish(&mut directory, peer);
        assert!(matches!(
            offer(&directory, peer, current.id, OFFER),
            IncomingReservation::Claimed(IncomingClaim::Crossed(_))
        ));

        assert_eq!(
            directory.activate_call(peer, replaced.id, call, Some(OFFER)),
            Activation::CallOver
        );
        assert_eq!(
            directory.activate_call(peer, current.id, call, Some(OFFER)),
            Activation::Started
        );
        assert_eq!(
            directory.activate_call(peer, replaced.id, call, Some(OFFER)),
            Activation::CallOver
        );

        directory.settle(peer, current.id, call, true, notice());
        assert_eq!(slot.current(), CallSlotState::AwaitingRedrive);
    }

    /// The peer's offer crossed the user's own call, which answered it.
    #[tokio::test]
    async fn the_answer_to_a_crossed_offer_ends_with_the_users_own_call() {
        for hung_up in [false, true] {
            let (mut directory, slot) = directory();
            let peer = SecretKey::generate().public();
            let session = publish(&mut directory, peer);
            assert!(matches!(start(&mut directory, peer), CallStart::Started(_)));
            assert!(matches!(
                offer(&directory, peer, session.id, OFFER),
                IncomingReservation::Claimed(IncomingClaim::Crossed(_))
            ));
            let replacement = publish(&mut directory, peer);
            if hung_up {
                assert!(slot.end(slot.snapshot().id(), None));
            }

            let redriven = offer(&directory, peer, replacement.id, OFFER);

            assert_eq!(
                matches!(
                    redriven,
                    IncomingReservation::Claimed(IncomingClaim::Crossed(_))
                ),
                !hung_up
            );
        }
    }

    #[test]
    fn session_error_defers_a_pending_call_to_a_candidate_that_can_redrive_it() {
        let (events, mut heard) = FrontendEvents::recorded();
        let (mut directory, slot) = directory_heard_by(events);
        let peer = SecretKey::generate().public();
        let session = publish(&mut directory, peer);
        let _pending = outgoing(&mut directory, peer, session.id);
        let (_candidate, lease) = defer(&mut directory, peer);
        directory.end_call_on_session_error(peer, session.id, notice());
        assert_eq!(slot.current(), CallSlotState::PendingOutgoing);

        drop(lease);
        let stale = session;
        let session = publish(&mut directory, peer);
        directory.end_call_on_session_error(peer, stale.id, notice());
        assert_eq!(
            slot.current(),
            CallSlotState::PendingOutgoing,
            "a replaced session never ends its successor's call"
        );
        assert!(heard.call_states().is_empty());

        directory.end_call_on_session_error(peer, session.id, notice());
        assert_eq!(slot.current(), CallSlotState::Idle);
        assert_eq!(heard.call_states().len(), 1);
    }
}
