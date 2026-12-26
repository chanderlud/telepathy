//! The call slot: the one call the user can be in, and every fact about it.
//!
//! Rooms, audio tests and identity switches take the slot as well as direct calls. A direct
//! call is in one of the phases of [`Phase`], and each phase holds what is only true during
//! it: the offer the user placed, the prompt that asks the user, the user's consent to the
//! peer's offer, and the wait for a caller whose session was lost. All of that changes under
//! one lock and goes away with the call.
use crate::internal::Result;
use crate::internal::call::session_stopped_notice;
use crate::internal::directory::{IncomingOffers, OfferOver, REDRIVE_WINDOW};
use crate::internal::error::{CallEndMessage, Error};
use crate::internal::frontend_events::FrontendEvents;
use crate::internal::messages::GoodbyeReason;
use crate::internal::runtime::{JoinHandle, spawn_task};
use crate::types::CallState;
use iroh::PublicKey;
use std::pin::Pin;
use std::sync::{Arc, Mutex as StdMutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;
#[cfg(target_family = "wasm")]
use telepathy_audio::WebAudioWrapper;
use tokio::sync::{Notify, oneshot, watch};
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::{CancellationToken, DropGuard};
use tracing::{debug, info};
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::{std::Instant, tokio::sleep_until};

/// What holds the slot, as others see it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CallSlotState {
    Idle,
    PendingIncoming,
    PendingOutgoing,
    ActiveDirect,
    /// Held for an accepted call whose session went away, until the caller
    /// re-drives it on a replacement or the wait ends.
    AwaitingRedrive,
    RoomCall,
    AudioTest,
    /// Held while prepared identity switching owns the call slot.
    IdentitySwitch,
}

/// Names one call from when it takes the slot until it ends. A simultaneous dial and a hold
/// keep it, so whoever carries it can tell its own call from a later one with the same peer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct CallId(pub(crate) u64);

/// What held the slot at one moment. `generation` is the [`CallId`] of the call, or of the
/// last one while the slot is idle.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CallSlotSnapshot {
    pub state: CallSlotState,
    pub direct_peer: Option<PublicKey>,
    pub generation: u64,
}

impl CallSlotSnapshot {
    pub(crate) fn id(&self) -> CallId {
        CallId(self.generation)
    }
}

/// What the user hears when a call ends: the message, and whether the remote side caused it.
pub(crate) type EndNotice = (String, bool);

/// The user's own offer to a peer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OwnOffer {
    pub(crate) id: u64,
    /// Whether a session has sent it, so that the peer may know of it.
    pub(crate) sent: bool,
    /// Fixed when its first `Hello` is written. Sending it again on another session keeps it.
    pub(crate) deadline: Option<Instant>,
}

impl OwnOffer {
    pub(crate) fn new() -> Self {
        Self {
            id: Uuid::new_v4().as_u64_pair().0,
            sent: false,
            deadline: None,
        }
    }
}

/// The user's consent to an offer of the peer. It answers that offer for as long as the call
/// it was given for lasts.
#[derive(Clone, Copy)]
struct Acceptance {
    offer_id: u64,
    /// The session that answers the offer with it now. The user can also answer while the
    /// caller moves its offer to another session, and then none does yet.
    session: Option<Uuid>,
    /// How long the caller may re-drive the offer on another session. Fixed when the
    /// user accepts, and gone once the caller withdraws the offer.
    until: Option<Instant>,
}

impl Acceptance {
    fn new(peer: PublicKey, offer_id: u64, session: Option<Uuid>, offers: &IncomingOffers) -> Self {
        offers.accepted(peer);
        // A withdrawal that arrived first stands.
        let withdrawn = offers.receive(peer, offer_id).is_withdrawn();
        Self {
            offer_id,
            session,
            until: (!withdrawn).then(|| Instant::now() + REDRIVE_WINDOW),
        }
    }

    /// Until when the caller may still move the offer to another session.
    fn live_until(&self) -> Option<Instant> {
        self.until.filter(|until| Instant::now() < *until)
    }

    /// Whether `session` may answer `offer_id` with it. One session cannot use it twice.
    fn carries_to(&self, offer_id: u64, session: Uuid) -> bool {
        self.offer_id == offer_id && self.session != Some(session) && self.live_until().is_some()
    }
}

/// The offer an accept prompt answers and when it expires.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PromptOffer {
    pub(crate) offer_id: u64,
    /// The offer's deadline, fixed when the callee first received it.
    pub(crate) deadline: Instant,
}

/// How an offer the user was asked about was settled. The negotiation that waits for it
/// answers the caller.
#[derive(Debug)]
pub(crate) enum PromptOutcome {
    Accepted,
    Declined,
    /// The offer reached its deadline.
    Unanswered,
    /// The platform prompt died without an answer.
    Failed(Error),
}

/// The wait of a negotiation for the answer to an open prompt. The user may accept at the very
/// moment the negotiation stops waiting, and then its session has the call. Dropping this
/// without having read that gives the call up as one that lost its session.
pub(crate) struct PendingAnswer {
    slot: CallSlot,
    call: CallId,
    session: Uuid,
    outcome: oneshot::Receiver<PromptOutcome>,
}

impl PendingAnswer {
    /// Stops waiting because the negotiation is over, with or without its session.
    pub(crate) fn leave(mut self, session_lost: bool) {
        self.give_up(session_lost);
    }

    fn give_up(&mut self, session_lost: bool) {
        self.outcome.close();
        if let Ok(PromptOutcome::Accepted) = self.outcome.try_recv() {
            let notice = session_stopped_notice();
            self.slot
                .settle(self.call, self.session, session_lost, notice);
        }
    }
}

impl Future for PendingAnswer {
    type Output = std::result::Result<PromptOutcome, oneshot::error::RecvError>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.outcome).poll(context)
    }
}

impl Drop for PendingAnswer {
    fn drop(&mut self) {
        self.give_up(true);
    }
}

/// An accepted call that moved to `session`. Dropping this before the session took the call
/// gives it up as one that lost its session.
pub(crate) struct CarriedCall {
    slot: CallSlot,
    session: Uuid,
    call: CallId,
    given_up: bool,
}

impl CarriedCall {
    /// The session goes on with the call and settles it.
    pub(crate) fn take(mut self) -> CallId {
        self.given_up = false;
        self.call
    }
}

impl Drop for CarriedCall {
    fn drop(&mut self) {
        if self.given_up {
            let notice = session_stopped_notice();
            self.slot.settle(self.call, self.session, true, notice);
        }
    }
}

/// An offer the user has not answered yet. It stays open while the caller moves the offer
/// to another session.
struct Prompt {
    offer: PromptOffer,
    /// The session whose negotiation waits for the outcome. Once the receiver is closed that
    /// negotiation is gone, and the prompt waits for the offer on another session.
    listener: (Uuid, oneshot::Sender<PromptOutcome>),
    /// Closes the platform prompt.
    cancel: Arc<Notify>,
    /// Tells the prompt's task that the prompt is closed. The value is what a user hears who
    /// accepted it just too late, unless the frontend needs no notice.
    closed: watch::Sender<Option<EndNotice>>,
    offers: IncomingOffers,
}

impl Prompt {
    /// Closes the platform prompt. A user who accepts it at that moment hears `too_late`.
    /// This happens while the slot is locked, so whoever finds that the call does not ring any
    /// more also finds the notice.
    fn close(&self, too_late: Option<EndNotice>) {
        self.closed.send_replace(too_late);
        self.cancel.notify_one();
    }
}

/// Opens the platform prompt, which closes when the notification fires.
pub(crate) type OpenPrompt = Box<dyn FnOnce(&Arc<Notify>) -> JoinHandle<bool> + Send>;

struct Call {
    id: CallId,
    kind: CallKind,
}

enum CallKind {
    Direct(DirectCall),
    Exclusive(Exclusive),
}

/// What holds the slot without a peer.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Exclusive {
    Room,
    AudioTest,
    IdentitySwitch,
}

struct DirectCall {
    peer: PublicKey,
    /// Whether the frontend heard that the call connected. It hears that once, also when the
    /// call moves to another session.
    connected: bool,
    phase: Phase,
}

enum Phase {
    /// The user's own call, which the current session with the peer places.
    Dialing {
        /// Set once a session offers the call.
        offer: Option<OwnOffer>,
    },
    /// The peer's offer waits for the user, who does not see it as a call yet.
    Ringing(Prompt),
    /// The user accepted, and the session of the acceptance sets the call up.
    Accepted(Acceptance),
    /// The controller on `session` runs the call and ends it once its audio and video have
    /// stopped.
    Active {
        session: Uuid,
        acceptance: Option<Acceptance>,
        hung_up: bool,
    },
    /// The accepted call lost its session and waits for the caller to send its offer again.
    Held {
        acceptance: Acceptance,
        /// The end the frontend hears if the caller never does.
        notice: EndNotice,
        /// Stops the timer that ends the wait. Dropped once the wait is over.
        _timer: DropGuard,
    },
}

impl Phase {
    fn acceptance(&mut self) -> Option<&mut Acceptance> {
        match self {
            Phase::Accepted(acceptance) | Phase::Held { acceptance, .. } => Some(acceptance),
            Phase::Active { acceptance, .. } => acceptance.as_mut(),
            Phase::Dialing { .. } | Phase::Ringing(_) => None,
        }
    }
}

struct Current {
    last_id: u64,
    call: Option<Call>,
    /// The web build's microphone, from when the call opens it until its audio takes it.
    #[cfg(target_family = "wasm")]
    web_input: Option<WebAudioWrapper>,
}

impl Current {
    fn begin(&mut self, kind: CallKind) -> CallId {
        self.last_id = self.last_id.wrapping_add(1);
        let id = CallId(self.last_id);
        self.call = Some(Call { id, kind });
        id
    }

    fn begin_direct(&mut self, peer: PublicKey, phase: Phase) -> CallId {
        self.begin(CallKind::Direct(DirectCall {
            peer,
            connected: false,
            phase,
        }))
    }

    fn is_current(&self, id: CallId) -> bool {
        self.call.as_ref().is_some_and(|call| call.id == id)
    }

    /// Whether the slot holds a call the frontend shows, whose end it is going to hear.
    fn is_shown(&self) -> bool {
        match self.call.as_ref().map(|call| &call.kind) {
            Some(CallKind::Direct(direct)) => !matches!(direct.phase, Phase::Ringing(_)),
            Some(CallKind::Exclusive(holder)) => matches!(holder, Exclusive::Room),
            None => false,
        }
    }

    fn direct(&mut self) -> Option<(CallId, &mut DirectCall)> {
        match &mut self.call {
            Some(Call {
                id,
                kind: CallKind::Direct(direct),
            }) => Some((*id, direct)),
            _ => None,
        }
    }

    fn direct_with(&mut self, peer: PublicKey) -> Option<(CallId, &mut DirectCall)> {
        self.direct().filter(|(_, direct)| direct.peer == peer)
    }

    fn direct_call(&mut self, id: CallId) -> Option<&mut DirectCall> {
        self.direct()
            .filter(|(current, _)| *current == id)
            .map(|(_, direct)| direct)
    }

    /// Takes the call `id` out of the slot if it rings.
    fn take_ringing(&mut self, id: CallId) -> Option<(PublicKey, Prompt)> {
        match self.call.take() {
            Some(Call {
                id: ringing,
                kind:
                    CallKind::Direct(DirectCall {
                        peer,
                        phase: Phase::Ringing(prompt),
                        ..
                    }),
            }) if ringing == id => Some((peer, prompt)),
            call => {
                self.call = call;
                None
            }
        }
    }

    /// Whether `session` may answer `peer`'s `offer_id` with the acceptance the user gave
    /// on another session.
    fn can_carry_acceptance(&mut self, peer: PublicKey, offer_id: u64, session: Uuid) -> bool {
        self.direct_with(peer).is_some_and(|(_, direct)| {
            !matches!(direct.phase, Phase::Active { hung_up: true, .. })
                && direct
                    .phase
                    .acceptance()
                    .is_some_and(|acceptance| acceptance.carries_to(offer_id, session))
        })
    }

    fn snapshot(&self) -> CallSlotSnapshot {
        let (state, direct_peer) = match self.call.as_ref().map(|call| &call.kind) {
            None => (CallSlotState::Idle, None),
            Some(CallKind::Exclusive(holder)) => {
                let state = match holder {
                    Exclusive::Room => CallSlotState::RoomCall,
                    Exclusive::AudioTest => CallSlotState::AudioTest,
                    Exclusive::IdentitySwitch => CallSlotState::IdentitySwitch,
                };
                (state, None)
            }
            Some(CallKind::Direct(direct)) => {
                let state = match direct.phase {
                    Phase::Dialing { .. } => CallSlotState::PendingOutgoing,
                    Phase::Ringing(_) | Phase::Accepted(_) => CallSlotState::PendingIncoming,
                    Phase::Active { .. } => CallSlotState::ActiveDirect,
                    Phase::Held { .. } => CallSlotState::AwaitingRedrive,
                };
                (state, Some(direct.peer))
            }
        };
        CallSlotSnapshot {
            state,
            direct_peer,
            generation: self.last_id,
        }
    }
}

#[derive(Clone)]
pub struct CallSlot {
    current: Arc<StdMutex<Current>>,
    /// Notified on every change of the call.
    changed: Arc<Notify>,
    /// Call states are emitted while the slot is locked. The frontend cannot tell which call
    /// one belongs to, so it has to hear a call's last one before the next call's first.
    /// Emitting queues the state and never waits or calls back into the slot.
    events: FrontendEvents,
}

impl CallSlot {
    pub(crate) fn new(events: FrontendEvents) -> Self {
        Self {
            events,
            current: Arc::new(StdMutex::new(Current {
                last_id: 0,
                call: None,
                #[cfg(target_family = "wasm")]
                web_input: None,
            })),
            changed: Arc::new(Notify::new()),
        }
    }

    /// Under the lock the slot sends on channels, wakes and spawns tasks, and takes the locks
    /// of the offer registries, which never take this one. None of that waits. A panic in it
    /// leaves the old call, the new one or none in the slot, and later callers can go on from
    /// each of these.
    fn lock(&self) -> MutexGuard<'_, Current> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // Observations.

    pub fn current(&self) -> CallSlotState {
        self.snapshot().state
    }

    pub fn snapshot(&self) -> CallSlotSnapshot {
        self.lock().snapshot()
    }

    pub(crate) fn is_current(&self, id: CallId) -> bool {
        self.lock().is_current(id)
    }

    /// The user's own call to `peer` that nobody has answered.
    pub(crate) fn own_call(&self, peer: PublicKey) -> Option<CallId> {
        self.lock()
            .direct_with(peer)
            .filter(|(_, direct)| matches!(direct.phase, Phase::Dialing { .. }))
            .map(|(id, _)| id)
    }

    /// Whether `id` is the user's own call that nobody has answered.
    pub(crate) fn is_dialing(&self, id: CallId) -> bool {
        self.lock()
            .direct_call(id)
            .is_some_and(|direct| matches!(direct.phase, Phase::Dialing { .. }))
    }

    /// Takes an idle slot for `holder`. Returns `None` when a call or anything else holds it.
    pub(crate) fn acquire(&self, holder: Exclusive) -> Option<CallId> {
        let mut current = self.lock();
        let idle = current.call.is_none();
        idle.then(|| current.begin(CallKind::Exclusive(holder)))
    }

    /// Waits until the call that held the slot when `owner` was observed is over.
    pub async fn wait_for_release(&self, owner: CallSlotSnapshot) {
        self.wait_until_over(owner.id()).await;
    }

    pub(crate) async fn wait_until_over(&self, id: CallId) {
        self.wait_until(|current| !current.is_current(id)).await;
    }

    /// Resolves once the user hung up on the active call `id` or it is over.
    pub(crate) async fn hang_up_requested(&self, id: CallId) {
        self.wait_until(|current| {
            current
                .direct_call(id)
                .is_none_or(|direct| matches!(direct.phase, Phase::Active { hung_up: true, .. }))
        })
        .await;
    }

    /// Waits until the slot is no longer exactly `expected`.
    pub(crate) async fn wait_for_change(&self, expected: CallSlotSnapshot) {
        self.wait_until(|current| current.snapshot() != expected)
            .await;
    }

    async fn wait_until(&self, mut condition: impl FnMut(&mut Current) -> bool) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if condition(&mut self.lock()) {
                return;
            }
            changed.await;
        }
    }

    // The web build's microphone.

    /// Gives the call `id` the microphone it opened. The input is closed instead when the
    /// call ended, became active or lost its session while it was opening, or already has one.
    /// An active call took its input when its audio started and never looks for another. A
    /// held call has no audio, and the browser would show that it records.
    #[cfg(target_family = "wasm")]
    pub(crate) fn install_web_input(&self, id: CallId, input: WebAudioWrapper) {
        let mut current = self.lock();
        let is_set_up = !matches!(
            current.snapshot().state,
            CallSlotState::ActiveDirect | CallSlotState::AwaitingRedrive
        );
        if current.is_current(id) && is_set_up && current.web_input.is_none() {
            current.web_input = Some(input);
            return;
        }
        // Closing the input calls into the browser, so the lock goes first.
        drop(current);
        drop(input);
    }

    /// Takes the microphone for the audio of the call `id`, if that is still the call.
    #[cfg(target_family = "wasm")]
    pub(crate) fn take_web_input(&self, id: CallId) -> Option<WebAudioWrapper> {
        let mut current = self.lock();
        if !current.is_current(id) {
            return None;
        }
        current.web_input.take()
    }

    #[cfg(target_family = "wasm")]
    pub(crate) fn web_input_sample_rate(&self) -> Option<u32> {
        let current = self.lock();
        current
            .web_input
            .as_ref()
            .map(|input| input.sample_rate as u32)
    }

    // The end of a call.

    /// Ends the call that holds the slot: frees it, tells the frontend, closes a microphone no
    /// audio took and wakes the waiters. The frontend hears nothing without a `notice`, after a
    /// hang-up, or of a call that only rang, which closes with its prompt. A held call ends
    /// with the notice it was held with.
    fn finish(&self, mut current: MutexGuard<'_, Current>, notice: Option<EndNotice>) {
        let Some(call) = current.call.take() else {
            return;
        };
        let notice = match call.kind {
            CallKind::Direct(DirectCall { peer, phase, .. }) => match phase {
                Phase::Ringing(prompt) => {
                    prompt.close(notice);
                    None
                }
                Phase::Held { notice: held, .. } => {
                    info!(event = "held_call_ended", peer.id = %peer);
                    notice.and(Some(held))
                }
                Phase::Active { hung_up: true, .. } => None,
                _ => notice,
            },
            CallKind::Exclusive(_) => notice,
        };
        if let Some((message, remote)) = notice {
            self.events
                .call_state(CallState::CallEnded(message, remote));
        }
        #[cfg(target_family = "wasm")]
        let input = current.web_input.take();
        // Closing the input calls into the browser, so the lock goes first.
        drop(current);
        #[cfg(target_family = "wasm")]
        drop(input);
        self.changed.notify_waiters();
    }

    /// Ends the call `id`, only while it holds the slot, so a late owner cannot end a newer
    /// one. The frontend hears the `notice` once and never after a hang-up. `None` is for an
    /// end the frontend already knows or never has to. Returns whether this ended the call.
    ///
    /// Call this last, once the call's audio and video have stopped: a frontend reacting to
    /// the notice can place the next call at once.
    pub(crate) fn end(&self, id: CallId, notice: Option<EndNotice>) -> bool {
        let current = self.lock();
        let owned = current.is_current(id);
        if owned {
            self.finish(current, notice);
        } else {
            debug!(event = "call_end_skipped_not_owner", ?id, current = ?current.snapshot());
        }
        owned
    }

    /// Settles the call `id` after `session` stopped carrying it. An accepted call that lost
    /// its session is held for as long as the acceptance lasts, because the caller may send the
    /// offer again on another one. Over a relay the caller's side can take seconds to finish
    /// the replacement, so nothing shorter is safe. Any other call ends with `notice`.
    ///
    /// One that another session has taken over is left alone, and so is the user's own call
    /// that lost its session, which a replacement places again or the session's end ends.
    pub(crate) fn settle(&self, id: CallId, session: Uuid, session_lost: bool, notice: EndNotice) {
        let mut current = self.lock();
        let Some(direct) = current.direct_call(id) else {
            return;
        };
        let acceptance = match &direct.phase {
            Phase::Dialing { .. } if session_lost => return,
            Phase::Dialing { .. } => None,
            Phase::Accepted(acceptance) if acceptance.session == Some(session) => Some(*acceptance),
            Phase::Active {
                session: running,
                acceptance,
                hung_up,
            } if *running == session => {
                acceptance.filter(|given| given.session == Some(session) && !hung_up)
            }
            _ => return,
        };
        let holdable = acceptance.filter(|_| session_lost);
        match holdable.and_then(|acceptance| Some((acceptance, acceptance.live_until()?))) {
            Some((acceptance, until)) => {
                info!(event = "accepted_call_held", peer.id = %direct.peer);
                direct.phase = self.held(id, acceptance, until, notice);
                drop(current);
                self.changed.notify_waiters();
            }
            None => self.finish(current, Some(notice)),
        }
    }

    /// The phase of the call `id` while it waits for the caller, with the timer that ends it.
    fn held(&self, id: CallId, acceptance: Acceptance, until: Instant, notice: EndNotice) -> Phase {
        let timer = CancellationToken::new();
        let resolved = timer.clone();
        let slot = self.clone();
        spawn_task(async move {
            tokio::select! {
                _ = resolved.cancelled() => {}
                _ = sleep_until(until) => slot.end_held(id),
            }
        });
        Phase::Held {
            acceptance,
            notice,
            _timer: timer.drop_guard(),
        }
    }

    /// Ends the call `id` if it is held, because the caller never sent its offer again.
    fn end_held(&self, id: CallId) {
        let mut current = self.lock();
        let held = current
            .direct_call(id)
            .is_some_and(|direct| matches!(direct.phase, Phase::Held { .. }));
        if held {
            self.finish(current, Some(session_stopped_notice()));
        }
    }

    /// The caller withdrew `offer_id`. A call that rings for it, is held for it or has not
    /// connected yet ends, whichever session handled it. One that runs hears of it on its own
    /// session, and no other session may take it over. The user's own call goes on.
    ///
    /// `offers` learns of it while the slot is locked, so a session that claims the offer finds
    /// either both or neither.
    pub(crate) fn withdraw(&self, peer: PublicKey, offer_id: u64, offers: &IncomingOffers) {
        let current = self.lock();
        offers.withdraw(peer, offer_id);
        self.end_offered(current, peer, offer_id);
    }

    /// The caller hung up on `offer_id` with a goodbye, which names no offer and can belong to
    /// an earlier call. This ends the call as [`Self::withdraw`] does, but the caller may still
    /// send the offer again.
    pub(crate) fn caller_left(&self, peer: PublicKey, offer_id: u64) {
        self.end_offered(self.lock(), peer, offer_id);
    }

    fn end_offered(&self, mut current: MutexGuard<'_, Current>, peer: PublicKey, offer_id: u64) {
        let Some((_, direct)) = current.direct_with(peer) else {
            return;
        };
        let over = match &mut direct.phase {
            Phase::Ringing(prompt) => prompt.offer.offer_id == offer_id,
            phase => {
                let unconnected = matches!(phase, Phase::Accepted(_) | Phase::Held { .. });
                match phase.acceptance() {
                    Some(acceptance) if acceptance.offer_id == offer_id => {
                        acceptance.until = None;
                        unconnected
                    }
                    _ => false,
                }
            }
        };
        if over {
            let message = CallEndMessage::from_goodbye_reason(GoodbyeReason::None);
            self.finish(current, Some((message.into_string(), true)));
        }
    }

    /// Ends the direct call with `peer`, or with anyone, unless a controller runs it. That one
    /// cannot be held any more. The contact is gone, or the iteration drains.
    pub(crate) fn abandon(&self, peer: Option<PublicKey>) {
        let mut current = self.lock();
        let Some((_, direct)) = current.direct() else {
            return;
        };
        if peer.is_some_and(|peer| peer != direct.peer) {
            return;
        }
        if let Phase::Active { acceptance, .. } = &mut direct.phase {
            if let Some(acceptance) = acceptance {
                acceptance.until = None;
            }
        } else {
            self.finish(current, Some(session_stopped_notice()));
        }
    }

    /// Ends the user's own call to `peer` that nobody has answered.
    pub(crate) fn end_own_call(&self, peer: PublicKey, notice: EndNotice) {
        if let Some(id) = self.own_call(peer) {
            self.end(id, Some(notice));
        }
    }

    /// Ends the call that rings for `peer`, only the call `id` if given.
    pub(crate) fn end_ringing(&self, peer: PublicKey, id: Option<CallId>) {
        let mut current = self.lock();
        let rings = current.direct_with(peer).is_some_and(|(ringing, direct)| {
            matches!(direct.phase, Phase::Ringing(_)) && id.is_none_or(|id| id == ringing)
        });
        if rings {
            self.finish(current, Some(session_stopped_notice()));
        }
    }

    /// The user hangs up on the call `id`. An active call ends once its controller has stopped
    /// it. Any other is over at once, and the negotiation that worked on it finds it gone and
    /// tells the peer. The user's own offer, if a session sent it, goes to `withdraw` in the same
    /// moment, because a session that replaces the current one may have to deliver that.
    pub(crate) fn hang_up(&self, id: CallId, withdraw: impl FnOnce(PublicKey, u64)) {
        let mut current = self.lock();
        let Some(direct) = current.direct_call(id) else {
            return;
        };
        match &mut direct.phase {
            Phase::Active { hung_up, .. } => {
                *hung_up = true;
                drop(current);
                self.changed.notify_waiters();
            }
            Phase::Ringing(_) => self.refuse_prompt(id, current, PromptOutcome::Declined),
            Phase::Dialing { offer: Some(offer) } if offer.sent => {
                withdraw(direct.peer, offer.id);
                self.finish(current, None);
            }
            _ => self.finish(current, None),
        }
    }

    // The user's own call.

    /// Starts the user's own call to `peer`, or accepts the offer of `peer` that rings.
    pub(crate) fn start(&self, peer: PublicKey) -> StartedCall {
        let mut current = self.lock();
        if current.call.is_none() {
            let dialing = Phase::Dialing { offer: None };
            return StartedCall::Placed(current.begin_direct(peer, dialing));
        }
        match current.direct_with(peer) {
            Some((id, direct)) => match direct.phase {
                Phase::Ringing(_) => {
                    self.accept_prompt(id, current);
                    StartedCall::Answered(id)
                }
                Phase::Dialing { .. } | Phase::Accepted(_) => StartedCall::InProgress,
                Phase::Active { .. } | Phase::Held { .. } => StartedCall::Busy,
            },
            None => StartedCall::Busy,
        }
    }

    /// The offer that places the user's call `id`. Every session that places it sends the
    /// same one. Returns `None` once the call is over.
    pub(crate) fn own_offer(&self, id: CallId) -> Option<OwnOffer> {
        match &mut self.lock().direct_call(id)?.phase {
            Phase::Dialing { offer, .. } => Some(*offer.get_or_insert_with(OwnOffer::new)),
            _ => None,
        }
    }

    /// A session is about to send the offer of the call `id`. From here on a hang-up withdraws
    /// it. Returns `false` when the call is over, and then nothing may be sent.
    pub(crate) fn sending_own_offer(&self, id: CallId) -> bool {
        let mut current = self.lock();
        match current.direct_call(id).map(|direct| &mut direct.phase) {
            Some(Phase::Dialing { offer: Some(offer) }) => {
                offer.sent = true;
                true
            }
            _ => false,
        }
    }

    /// When the offer of the call `id` expires: `window` after its first `Hello` was written,
    /// which is now unless another session wrote it before.
    pub(crate) fn own_offer_deadline(&self, id: CallId, window: Duration) -> Instant {
        let deadline = Instant::now() + window;
        match self.lock().direct_call(id).map(|direct| &mut direct.phase) {
            Some(Phase::Dialing {
                offer: Some(offer), ..
            }) => *offer.deadline.get_or_insert(deadline),
            _ => deadline,
        }
    }

    // The peer's offer.

    /// Whether `session` may answer `peer`'s `offer_id` with the acceptance the user gave
    /// on another session.
    pub(crate) fn can_carry_acceptance(
        &self,
        peer: PublicKey,
        offer_id: u64,
        session: Uuid,
    ) -> bool {
        self.lock().can_carry_acceptance(peer, offer_id, session)
    }

    /// Claims the slot for `peer`'s `offer` on `session`, which has to be current.
    ///
    /// An offer the user already accepted continues its call, held or still connecting. One
    /// that crosses the user's own call to the peer is accepted by it. An open prompt for the
    /// same offer moves to `session`, and any other offer opens one if the slot is free or
    /// only an earlier offer of the peer rings. The frontend already shows an accepted call,
    /// so nothing that needs a prompt can take that over.
    ///
    /// Whether the offer is over is decided here, while the slot is locked. A withdrawal, an
    /// answer or the deadline comes either before that or finds the call this claims.
    pub(crate) fn claim_incoming(
        &self,
        peer: PublicKey,
        offer: PromptOffer,
        session: Uuid,
        offers: &IncomingOffers,
        open: OpenPrompt,
    ) -> IncomingClaim {
        let mut current = self.lock();
        let owner = current.snapshot();
        let idle = current.call.is_none();
        if !current.can_carry_acceptance(peer, offer.offer_id, session)
            && let Some(over) = offers.receive(peer, offer.offer_id).over(offer.deadline)
        {
            return IncomingClaim::Over(over);
        }
        let (listener, outcome) = oneshot::channel();
        let pending = |call| PendingAnswer {
            slot: self.clone(),
            call,
            session,
            outcome,
        };
        match current.direct_with(peer) {
            None if idle => {}
            None => return IncomingClaim::Busy { owner, open },
            Some((id, direct)) => match &mut direct.phase {
                Phase::Dialing { .. } => return IncomingClaim::Crossed(id),
                Phase::Accepted(acceptance) | Phase::Held { acceptance, .. } => {
                    if !acceptance.carries_to(offer.offer_id, session) {
                        return IncomingClaim::Busy { owner, open };
                    }
                    direct.phase = Phase::Accepted(Acceptance {
                        session: Some(session),
                        ..*acceptance
                    });
                    drop(current);
                    self.changed.notify_waiters();
                    return IncomingClaim::Accepted(CarriedCall {
                        slot: self.clone(),
                        session,
                        call: id,
                        given_up: true,
                    });
                }
                Phase::Active { .. } => return IncomingClaim::Busy { owner, open },
                Phase::Ringing(prompt) if prompt.offer.offer_id == offer.offer_id => {
                    prompt.listener = (session, listener);
                    return IncomingClaim::Prompting {
                        call: id,
                        outcome: pending(id),
                        transferred: true,
                    };
                }
                // The peer moved on to another offer, which is another call.
                Phase::Ringing(prompt) => {
                    prompt.close(Some(session_stopped_notice()));
                    current.call = None;
                    self.changed.notify_waiters();
                }
            },
        }
        if !offers.may_prompt(peer) {
            return IncomingClaim::Paused;
        }
        let cancel = Arc::new(Notify::new());
        let (closed, closing) = watch::channel(None);
        let call = current.begin_direct(
            peer,
            Phase::Ringing(Prompt {
                offer,
                listener: (session, listener),
                cancel: Arc::clone(&cancel),
                closed,
                offers: offers.clone(),
            }),
        );
        spawn_task(
            self.clone()
                .run_prompt(call, open, cancel, offer.deadline, closing),
        );
        IncomingClaim::Prompting {
            call,
            outcome: pending(call),
            transferred: false,
        }
    }

    /// Runs the platform prompt of the call `id` until the user answers, the offer reaches
    /// its `deadline` or something else closes it. An answer that is ready counts even then,
    /// because the frontend shows a call from the moment the user accepts it. One that comes
    /// after the prompt closed is waited for, however long the frontend takes to report it.
    async fn run_prompt(
        self,
        id: CallId,
        open: OpenPrompt,
        cancel: Arc<Notify>,
        deadline: Instant,
        mut closed: watch::Receiver<Option<EndNotice>>,
    ) {
        if closed.has_changed().unwrap_or(true) {
            return;
        }
        let mut prompt = open(&cancel);
        let over = async {
            tokio::select! {
                _ = sleep_until(deadline) => {
                    self.settle_prompt(id, Ok(None));
                }
                _ = closed.changed() => {}
            }
        };
        let answer = tokio::select! {
            biased;
            answer = &mut prompt => answer,
            _ = over => prompt.await,
        };
        let accepted = matches!(answer, Ok(true));
        let in_time = self.settle_prompt(id, answer.map(Some).map_err(Error::from));
        if accepted && !in_time {
            self.report_accepted_too_late(closed.borrow().clone());
        }
    }

    /// Tells the frontend that the call it shows since the user accepted its prompt was over
    /// by then. If a newer call has taken the slot, the frontend shows that one and must not
    /// take this for its end.
    fn report_accepted_too_late(&self, notice: Option<EndNotice>) {
        let current = self.lock();
        if !current.is_shown()
            && let Some((message, remote)) = notice
        {
            info!(event = "accepted_call_already_over");
            self.events
                .call_state(CallState::CallEnded(message, remote));
        }
    }

    /// Settles the prompt of the call `id` with the user's answer, or without one at the
    /// offer's deadline. Returns `false` when that call does not ring any more.
    fn settle_prompt(&self, id: CallId, answer: Result<Option<bool>>) -> bool {
        let mut current = self.lock();
        let rings = current
            .direct_call(id)
            .is_some_and(|direct| matches!(direct.phase, Phase::Ringing(_)));
        if !rings {
            return false;
        }
        let refused = match answer {
            Ok(Some(true)) => {
                self.accept_prompt(id, current);
                return true;
            }
            Ok(Some(false)) => PromptOutcome::Declined,
            Ok(None) => PromptOutcome::Unanswered,
            Err(error) => PromptOutcome::Failed(error),
        };
        self.refuse_prompt(id, current, refused);
        true
    }

    /// The user accepts the offer the call `id` rings for. The negotiation that waits for the
    /// answer goes on with the call. Without one the caller is moving its offer to another
    /// session, and the call is held for it.
    fn accept_prompt(&self, id: CallId, mut current: MutexGuard<'_, Current>) {
        let Some((peer, prompt)) = current.take_ringing(id) else {
            return;
        };
        prompt.close(None);
        // The outcome goes out while the slot is locked. Whether the negotiation got it decides
        // who has the call.
        let (session, listener) = prompt.listener;
        let session = listener
            .send(PromptOutcome::Accepted)
            .ok()
            .map(|()| session);
        let acceptance = Acceptance::new(peer, prompt.offer.offer_id, session, &prompt.offers);
        let phase = match session {
            Some(_) => Phase::Accepted(acceptance),
            None => {
                let until = acceptance.until.unwrap_or_else(Instant::now);
                self.held(id, acceptance, until, session_stopped_notice())
            }
        };
        let kind = CallKind::Direct(DirectCall {
            peer,
            connected: false,
            phase,
        });
        current.call = Some(Call { id, kind });
        drop(current);
        self.changed.notify_waiters();
    }

    /// Ends the call `id` that rings because the user did not accept it.
    fn refuse_prompt(
        &self,
        id: CallId,
        mut current: MutexGuard<'_, Current>,
        outcome: PromptOutcome,
    ) {
        let Some((peer, prompt)) = current.take_ringing(id) else {
            return;
        };
        let offer_id = prompt.offer.offer_id;
        let mut too_late = None;
        // Before the slot is free, so the same offer on another session finds the answer.
        match &outcome {
            PromptOutcome::Declined => prompt.offers.declined(peer, offer_id),
            PromptOutcome::Unanswered => {
                prompt.offers.unanswered(peer);
                too_late = Some(session_stopped_notice());
            }
            PromptOutcome::Accepted | PromptOutcome::Failed(_) => {}
        }
        prompt.close(too_late);
        drop(current);
        self.changed.notify_waiters();
        match prompt.listener.1.send(outcome) {
            Err(PromptOutcome::Unanswered) => {
                info!(event = "parked_accept_transfer_expired", peer.id = %peer, offer.id = offer_id);
            }
            Err(outcome) => {
                info!(event = "parked_prompt_refused", peer.id = %peer, offer.id = offer_id, ?outcome);
            }
            Ok(()) => {}
        }
    }

    // The controller's side.

    /// Hands the call `id` to the controller on `session`: the user's own call, or an accepted
    /// one that `session` answers. A call that is over stays over, so none can start one the
    /// user hung up on.
    ///
    /// `answered` is the peer's offer the controller answers, if it does. One that crossed the
    /// user's own call is accepted here, because calling the peer is the consent to it.
    pub(crate) fn activate(
        &self,
        id: CallId,
        session: Uuid,
        answered: Option<u64>,
        offers: &IncomingOffers,
    ) -> bool {
        let mut current = self.lock();
        let Some(direct) = current.direct_call(id) else {
            return false;
        };
        let acceptance = match &direct.phase {
            Phase::Dialing { .. } => answered
                .map(|offer_id| Acceptance::new(direct.peer, offer_id, Some(session), offers)),
            Phase::Accepted(acceptance) if acceptance.session == Some(session) => Some(*acceptance),
            _ => return false,
        };
        direct.phase = Phase::Active {
            session,
            acceptance,
            hung_up: false,
        };
        true
    }

    /// Tells the frontend that the active call `id` connected, unless it already shows it as
    /// connected because the call resumed on another session. Returns `false` when no
    /// controller runs the call or the user hung up first. The frontend then hears nothing of
    /// the call.
    pub(crate) fn report_connected(&self, id: CallId) -> bool {
        let mut current = self.lock();
        let Some(direct) = current.direct_call(id) else {
            return false;
        };
        if !matches!(direct.phase, Phase::Active { hung_up: false, .. }) {
            return false;
        }
        if !std::mem::replace(&mut direct.connected, true) {
            self.events.call_state(CallState::Connected);
        }
        true
    }
}

/// Holds the slot in a state no peer is part of until it is dropped, and never releases a
/// later owner's slot.
pub(crate) struct CallSlotLease {
    slot: CallSlot,
    id: CallId,
}

impl CallSlotLease {
    pub(crate) fn acquire(slot: &CallSlot, holder: Exclusive) -> Option<Self> {
        Some(Self {
            slot: slot.clone(),
            id: slot.acquire(holder)?,
        })
    }

    pub(crate) fn id(&self) -> CallId {
        self.id
    }
}

impl Drop for CallSlotLease {
    fn drop(&mut self) {
        self.slot.end(self.id, None);
    }
}

/// What a peer's offer finds at the call slot.
pub(crate) enum IncomingClaim {
    /// The user is asked, or still being asked if the prompt was `transferred` from another
    /// session. The outcome's sender goes away when the call ended without needing an answer
    /// or the offer arrived on yet another session.
    Prompting {
        call: CallId,
        outcome: PendingAnswer,
        transferred: bool,
    },
    /// The user already accepted this offer on another session.
    Accepted(CarriedCall),
    /// The offer crossed the user's own call to this peer, which accepts it.
    Crossed(CallId),
    /// The user just declined the peer or did not answer it.
    Paused,
    Over(OfferOver),
    /// Another call holds the slot.
    Busy {
        owner: CallSlotSnapshot,
        /// Given back for another try.
        open: OpenPrompt,
    },
}

/// What the user's start of a call did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum StartedCall {
    Placed(CallId),
    /// The peer was calling, so this accepted its offer.
    Answered(CallId),
    /// The user already placed or accepted a call with this peer.
    InProgress,
    Busy,
}

#[cfg(test)]
pub(crate) mod tests;
