//! The claim of a peer's offer on the slot.

use super::current::{Acceptance, Phase};
use super::prompt::Prompt;
use super::{CallId, CallSlot, CallSlotSnapshot, PendingAnswer, PromptOffer};
use crate::engine::call::session_stopped_notice;
use crate::engine::directory::{IncomingOffers, OfferOver};
use crate::engine::runtime::spawn_task;
use crate::types::IncomingCall;
use iroh::PublicKey;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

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
        ringtone: Option<Vec<u8>>,
    },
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

impl CallSlot {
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

    /// Claims the slot for `peer`'s `offer` on `session`, which has to be current. An
    /// offer the user already accepted continues its call, and nothing that needs a
    /// prompt can take that call over. Whether the offer is over is decided under the
    /// lock, so a withdrawal, an answer or the deadline comes either before that or finds
    /// the call this claims.
    pub(crate) fn claim_incoming(
        &self,
        peer: PublicKey,
        offer: PromptOffer,
        session: Uuid,
        offers: &IncomingOffers,
        ringtone: Option<Vec<u8>>,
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
            None => return IncomingClaim::Busy { owner, ringtone },
            Some((id, direct)) => match &mut direct.phase {
                Phase::Dialing { .. } => return IncomingClaim::Crossed(id),
                Phase::Accepted(acceptance) | Phase::Held { acceptance, .. } => {
                    if !acceptance.carries_to(offer.offer_id, session) {
                        return IncomingClaim::Busy { owner, ringtone };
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
                Phase::Active { .. } => return IncomingClaim::Busy { owner, ringtone },
                Phase::Ringing(prompt) if prompt.offer.offer_id == offer.offer_id => {
                    prompt.listener = (session, listener);
                    return IncomingClaim::Prompting {
                        call: id,
                        outcome: pending(id),
                        transferred: true,
                    };
                }
                // The peer moved on to another offer, which is another call.
                Phase::Ringing(_) => {
                    self.events.incoming_call_closed(id);
                    current.call = None;
                    self.changed.notify_waiters();
                }
            },
        }
        if !offers.may_prompt(peer) {
            return IncomingClaim::Paused;
        }
        let watch = CancellationToken::new();
        let settled = watch.clone();
        let call = current.begin_direct(
            peer,
            Phase::Ringing(Prompt {
                offer,
                listener: (session, listener),
                _watch: watch.drop_guard(),
                offers: offers.clone(),
            }),
        );
        let not_shown = self.events.incoming_call(IncomingCall {
            prompt_id: call.0,
            peer_id: peer.to_string(),
            ringtone,
        });
        spawn_task(
            self.clone()
                .watch_prompt(call, offer.deadline, not_shown, settled),
        );
        IncomingClaim::Prompting {
            call,
            outcome: pending(call),
            transferred: false,
        }
    }
}
