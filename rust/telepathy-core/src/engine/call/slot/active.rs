//! The call that a controller runs.

use super::current::{Acceptance, Phase};
use super::{CallId, CallSlot};
use crate::engine::directory::IncomingOffers;
use crate::types::CallState;
use uuid::Uuid;

/// What became of a call that a controller wanted to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Activation {
    Started,
    /// The call is over, or another session has it.
    CallOver,
    /// The peer withdrew the crossing offer that would have started the user's own call. That
    /// call still waits for the answer to its own offer.
    OfferWithdrawn,
}

impl CallSlot {
    /// Hands the call `id` to the controller on `session`. `answered` is the peer's offer
    /// the controller answers, if any. One that crossed the user's own call is accepted
    /// here, because calling the peer is the consent to it. If the peer has withdrawn it,
    /// the user's own call goes on.
    pub(crate) fn activate(
        &self,
        id: CallId,
        session: Uuid,
        answered: Option<u64>,
        offers: &IncomingOffers,
    ) -> Activation {
        let mut current = self.lock();
        let Some(direct) = current.direct_call(id) else {
            return Activation::CallOver;
        };
        let acceptance = match &direct.phase {
            Phase::Dialing { .. } => match answered {
                Some(offer_id) if !offers.still_stands(direct.peer, offer_id) => {
                    return Activation::OfferWithdrawn;
                }
                Some(offer_id) => Some(Acceptance::new(
                    direct.peer,
                    offer_id,
                    Some(session),
                    offers,
                )),
                None => None,
            },
            Phase::Accepted(acceptance) if acceptance.session == Some(session) => Some(*acceptance),
            _ => return Activation::CallOver,
        };
        direct.phase = Phase::Active {
            session,
            acceptance,
            hung_up: false,
        };
        Activation::Started
    }

    /// Tells the frontend once that the active call `id` connected, however often it
    /// resumes on another session. Returns `false` when no controller runs the call or
    /// the user hung up first.
    pub(crate) fn report_connected(&self, id: CallId) -> bool {
        let mut current = self.lock();
        let Some(direct) = current.direct_call(id) else {
            return false;
        };
        if !matches!(direct.phase, Phase::Active { hung_up: false, .. }) {
            return false;
        }
        if !std::mem::replace(&mut direct.connected, true) {
            self.events.call_state(id, CallState::Connected);
        }
        true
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

    /// Whether the caller withdrew the offer that the active call `id` answers.
    pub(crate) fn is_withdrawn(&self, id: CallId) -> bool {
        self.lock().is_withdrawn(id)
    }

    /// Resolves once [`Self::is_withdrawn`].
    pub(crate) async fn withdrawal(&self, id: CallId) {
        self.wait_until(|current| current.is_withdrawn(id)).await;
    }
}
