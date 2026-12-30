//! The state of the call that holds the slot.

use super::prompt::Prompt;
use super::{CallId, CallSlotSnapshot, CallSlotState, EndNotice, Exclusive, OwnOffer};
use crate::engine::directory::{IncomingOffers, REDRIVE_WINDOW};
use iroh::PublicKey;
#[cfg(target_family = "wasm")]
use telepathy_audio::WebAudioWrapper;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
use tokio_util::sync::DropGuard;
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

pub(super) struct Current {
    pub(super) last_id: u32,
    pub(super) call: Option<Call>,
    /// The web build's microphone, from when the call opens it until its audio takes it.
    #[cfg(target_family = "wasm")]
    pub(super) web_input: Option<WebAudioWrapper>,
}

impl Current {
    pub(super) fn begin(&mut self, kind: CallKind) -> CallId {
        self.last_id = self.last_id.wrapping_add(1);
        let id = CallId(self.last_id);
        self.call = Some(Call { id, kind });
        id
    }

    pub(super) fn begin_direct(&mut self, peer: PublicKey, phase: Phase) -> CallId {
        self.begin(CallKind::Direct(DirectCall {
            peer,
            connected: false,
            phase,
        }))
    }

    pub(super) fn is_current(&self, id: CallId) -> bool {
        self.call.as_ref().is_some_and(|call| call.id == id)
    }

    pub(super) fn direct(&mut self) -> Option<(CallId, &mut DirectCall)> {
        match &mut self.call {
            Some(Call {
                id,
                kind: CallKind::Direct(direct),
            }) => Some((*id, direct)),
            _ => None,
        }
    }

    pub(super) fn direct_with(&mut self, peer: PublicKey) -> Option<(CallId, &mut DirectCall)> {
        self.direct().filter(|(_, direct)| direct.peer == peer)
    }

    pub(super) fn is_withdrawn(&mut self, id: CallId) -> bool {
        self.direct_call(id)
            .and_then(|direct| direct.phase.acceptance())
            .is_some_and(|acceptance| acceptance.withdrawn)
    }

    pub(super) fn direct_call(&mut self, id: CallId) -> Option<&mut DirectCall> {
        self.direct()
            .filter(|(current, _)| *current == id)
            .map(|(_, direct)| direct)
    }

    pub(super) fn rings(&mut self, id: CallId) -> bool {
        self.direct_call(id)
            .is_some_and(|direct| matches!(direct.phase, Phase::Ringing(_)))
    }

    /// Takes the call `id` out of the slot if it rings.
    pub(super) fn take_ringing(&mut self, id: CallId) -> Option<(PublicKey, Prompt)> {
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

    pub(super) fn can_carry_acceptance(
        &mut self,
        peer: PublicKey,
        offer_id: u64,
        session: Uuid,
    ) -> bool {
        self.direct_with(peer).is_some_and(|(_, direct)| {
            !matches!(direct.phase, Phase::Active { hung_up: true, .. })
                && direct
                    .phase
                    .acceptance()
                    .is_some_and(|acceptance| acceptance.carries_to(offer_id, session))
        })
    }

    pub(super) fn snapshot(&self) -> CallSlotSnapshot {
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

pub(super) struct Call {
    pub(super) id: CallId,
    pub(super) kind: CallKind,
}

pub(super) enum CallKind {
    Direct(DirectCall),
    Exclusive(Exclusive),
}

pub(super) struct DirectCall {
    pub(super) peer: PublicKey,
    /// Whether the frontend heard that the call connected. It hears that once, also when the
    /// call moves to another session.
    pub(super) connected: bool,
    pub(super) phase: Phase,
}

pub(super) enum Phase {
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
    pub(super) fn acceptance(&mut self) -> Option<&mut Acceptance> {
        match self {
            Phase::Accepted(acceptance) | Phase::Held { acceptance, .. } => Some(acceptance),
            Phase::Active { acceptance, .. } => acceptance.as_mut(),
            Phase::Dialing { .. } | Phase::Ringing(_) => None,
        }
    }
}

/// The user's consent to an offer of the peer. It answers that offer for as long as the call
/// it was given for lasts.
#[derive(Clone, Copy)]
pub(super) struct Acceptance {
    pub(super) offer_id: u64,
    /// The session that answers the offer with it now. The user can also answer while the
    /// caller moves its offer to another session, and then none does yet.
    pub(super) session: Option<Uuid>,
    /// How long the caller may re-drive the offer on another session. Fixed when the
    /// user accepts, and gone once the caller withdraws the offer.
    pub(super) until: Option<Instant>,
    /// The caller withdrew the offer, so it has left the call.
    pub(super) withdrawn: bool,
}

impl Acceptance {
    pub(super) fn new(
        peer: PublicKey,
        offer_id: u64,
        session: Option<Uuid>,
        offers: &IncomingOffers,
    ) -> Self {
        offers.accepted(peer);
        Self {
            offer_id,
            session,
            until: Some(Instant::now() + REDRIVE_WINDOW),
            withdrawn: false,
        }
    }

    /// Until when the caller may still move the offer to another session.
    pub(super) fn live_until(&self) -> Option<Instant> {
        self.until.filter(|until| Instant::now() < *until)
    }

    /// Whether `session` may answer `offer_id` with it. One session cannot use it twice.
    pub(super) fn carries_to(&self, offer_id: u64, session: Uuid) -> bool {
        self.offer_id == offer_id && self.session != Some(session) && self.live_until().is_some()
    }
}
