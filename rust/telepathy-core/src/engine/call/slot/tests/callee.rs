use super::{OFFER, notice, peer};
use crate::engine::call::slot::{
    CallId, CallSlot, CallSlotState, IncomingClaim, PendingAnswer, PromptOffer, PromptOutcome,
};
use crate::engine::directory::IncomingOffers;
use crate::engine::frontend_events::FrontendEvents;
use crate::engine::frontend_events::tests::Heard;
use crate::types::CallState;
use iroh::PublicKey;
use uuid::Uuid;

/// A callee, its slot and one peer that offers it calls on numbered sessions.
pub(super) struct Callee {
    pub(super) slot: CallSlot,
    pub(super) heard: Heard,
    pub(super) offers: IncomingOffers,
    pub(super) peer: PublicKey,
}

impl Callee {
    pub(super) fn new() -> Self {
        let (events, heard) = FrontendEvents::recorded();
        Self {
            slot: CallSlot::new(events),
            heard,
            offers: IncomingOffers::default(),
            peer: peer(),
        }
    }

    pub(super) fn offer(&self, offer_id: u64, session: Uuid) -> IncomingClaim {
        let offer = PromptOffer {
            offer_id,
            deadline: self.offers.receive(self.peer, offer_id).deadline,
        };
        self.slot
            .claim_incoming(self.peer, offer, session, &self.offers, None)
    }

    /// The peer's `OFFER` rings on a new session.
    pub(super) fn ringing() -> (Self, Ringing) {
        let callee = Self::new();
        let ringing = callee.ring(OFFER);
        (callee, ringing)
    }

    pub(super) fn ring(&self, offer_id: u64) -> Ringing {
        let session = Uuid::new_v4();
        let IncomingClaim::Prompting { call, outcome, .. } = self.offer(offer_id, session) else {
            panic!("the offer must ask the user");
        };
        Ringing {
            session,
            call,
            outcome,
        }
    }

    /// The user accepted `OFFER` on a session, whose negotiation goes on with it.
    pub(super) async fn accepted() -> (Self, Uuid, CallId) {
        let (callee, ringing) = Self::ringing();
        assert!(callee.slot.answer(ringing.call, true));
        assert!(matches!(ringing.outcome.await, Ok(PromptOutcome::Accepted)));
        let owner = callee.slot.snapshot();
        assert_eq!(owner.state, CallSlotState::PendingIncoming);
        (callee, ringing.session, owner.id())
    }

    /// The accepted call lost its session.
    pub(super) async fn held() -> (Self, CallId) {
        let (callee, session, owner) = Self::accepted().await;
        callee.slot.settle(owner, session, true, notice());
        assert_eq!(callee.slot.current(), CallSlotState::AwaitingRedrive);
        (callee, owner)
    }

    pub(super) fn hang_up(&self) {
        self.slot.hang_up(self.slot.snapshot().id(), |_, _| {});
    }

    /// Whether `offer_id` gets the call with the user's acceptance on `session`.
    pub(super) fn continues_on(&self, offer_id: u64, session: Uuid) -> bool {
        match self.offer(offer_id, session) {
            IncomingClaim::Accepted(call) => self.slot.is_current(call.take()),
            _ => false,
        }
    }

    pub(super) fn ends_heard(&mut self) -> usize {
        let states = self.heard.call_states();
        assert!(
            states
                .iter()
                .all(|state| matches!(state, CallState::CallEnded(..)))
        );
        states.len()
    }
}

/// An open prompt and the negotiation that waits for it.
pub(super) struct Ringing {
    pub(super) session: Uuid,
    pub(super) call: CallId,
    pub(super) outcome: PendingAnswer,
}
