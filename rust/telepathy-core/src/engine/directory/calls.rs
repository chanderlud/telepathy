//! Which session may carry a direct call. A closed directory behaves as if the session were
//! absent.

use super::{DirectoryHandle, DirectoryState, SessionRelation};
use crate::engine::call::slot::{Activation, CallId, EndNotice, IncomingClaim, PromptOffer};
use iroh::PublicKey;
use uuid::Uuid;

/// Slot decision for an incoming direct `Hello`.
pub(crate) enum IncomingReservation {
    /// This session is not current. `absent` means no session replaced it.
    Stale {
        absent: bool,
    },
    Claimed(IncomingClaim),
}

/// Outcome of re-driving a pending outgoing call on a new session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rearm {
    NotPending,
    NotCurrent,
    Notified,
}

impl DirectoryHandle {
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

    /// Records that the caller withdrew `offer_id` and ends a call that waits for it.
    pub(crate) fn withdraw_incoming(&self, peer: PublicKey, offer_id: u64) {
        self.call_slot
            .withdraw(peer, offer_id, &self.incoming_offers);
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
}

impl DirectoryState {
    /// Whether `session_id` may place the user's call `id` now.
    pub(crate) fn may_place(&self, peer: PublicKey, session_id: Uuid, id: CallId) -> bool {
        self.relation(peer, session_id) == SessionRelation::Current && self.call_slot.is_dialing(id)
    }

    /// Claims the slot for an incoming offer (see `CallSlot::claim_incoming`), only while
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

    /// Activates the pending call `id` (see `CallSlot::activate`) only on the current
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
    /// `CallSlot::settle`). A replaced session leaves the user's own call to its successor.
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
}
