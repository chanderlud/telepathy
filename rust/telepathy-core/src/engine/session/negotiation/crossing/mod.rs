//! What a session does with an offer from the peer while it has a call of its own with
//! that peer.

use crate::engine::session::messages::{ProtocolMessage, RejectReason};
use std::collections::VecDeque;

/// The call an offer asks for. A room generation is local to its client, so rooms are
/// compared by their hash alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::engine::session) enum CallKind {
    Direct,
    Room { hash: u64 },
}

impl CallKind {
    /// The kind of call a `Hello` with this room hash offers.
    pub(in crate::engine::session) fn of_offer(room_hash: Option<u64>) -> Self {
        room_hash.map_or(Self::Direct, |hash| Self::Room { hash })
    }
}

/// How a session answers an offer for another kind of call or another room, whether or
/// not the offers crossed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::engine::session) enum Refusal {
    /// This side is in a room, so a direct caller hears that it is busy.
    Busy,
    /// The offer is for a room this side is not in.
    NotInRoom,
}

impl Refusal {
    pub(in crate::engine::session) fn answer(self, offer_id: u64) -> ProtocolMessage {
        match self {
            Self::Busy => ProtocolMessage::Busy { offer_id },
            Self::NotInRoom => ProtocolMessage::Reject {
                offer_id,
                reason: RejectReason::Declined,
            },
        }
    }
}

/// A session that sent an offer and waits for the peer to answer it.
#[derive(Debug)]
pub(super) struct Offering {
    kind: CallKind,
    offer_id: u64,
    /// The lower public key gives way when two offers for the same call cross.
    yields: bool,
}

impl Offering {
    pub(super) fn new(kind: CallKind, offer_id: u64, local_key_sorts_first: bool) -> Self {
        Self {
            kind,
            offer_id,
            yields: local_key_sorts_first,
        }
    }

    pub(super) fn offer_id(&self) -> u64 {
        self.offer_id
    }

    pub(super) fn on_message(&self, message: &ProtocolMessage) -> OfferingStep {
        if let Some(answered) = message.answered_offer()
            && answered != self.offer_id
        {
            return OfferingStep::StaleAnswer { offer_id: answered };
        }
        match message {
            ProtocolMessage::Hello {
                room_hash,
                offer_id,
                ..
            } => match refusal_for(Some(self.kind), CallKind::of_offer(*room_hash)) {
                Some(refusal) => OfferingStep::DifferentCall {
                    offer_id: *offer_id,
                    refusal,
                },
                None if self.yields => OfferingStep::AnswerTheirs,
                None => OfferingStep::KeepWaiting,
            },
            ProtocolMessage::Withdraw { offer_id } => OfferingStep::PeerWithdrew {
                offer_id: *offer_id,
            },
            _ => OfferingStep::Handle,
        }
    }
}

/// What a message from the peer means to an [`Offering`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OfferingStep {
    /// The message answers the live offer or names no offer. The negotiation handles it.
    Handle,
    /// An answer to an earlier offer of this side, which says nothing about the live one.
    StaleAnswer { offer_id: u64 },
    /// The peer gave up an offer of its own. Only that offer is affected.
    PeerWithdrew { offer_id: u64 },
    /// The peer's offer for the same call crossed this one, and this side gives way: it
    /// answers the peer's offer and the peer ignores this side's.
    AnswerTheirs,
    /// The peer's offer for the same call crossed this one, and the peer gives way.
    KeepWaiting,
    /// The peer's offer is for another call, so neither offer can start one. The peer's
    /// gets the refusal and this side's own ends. An older peer may still accept that
    /// one, see [`VoidOffers`].
    DifferentCall { offer_id: u64, refusal: Refusal },
}

/// Offers of this side that can no longer start a call, although the peer may still
/// accept them. The peer would then run a call this side is not in, so such an acceptance
/// is answered with a goodbye.
#[derive(Debug, Default)]
pub(in crate::engine::session) struct VoidOffers(VecDeque<u64>);

impl VoidOffers {
    /// A peer has one live offer of this side to accept, so a few suffice.
    const REMEMBERED: usize = 4;

    pub(in crate::engine::session) fn mark(&mut self, offer_id: u64) {
        if self.0.len() == Self::REMEMBERED {
            self.0.pop_front();
        }
        self.0.push_back(offer_id);
    }

    /// Whether `offer_id` is void. It is forgotten then, because one goodbye ends the
    /// peer's call.
    pub(in crate::engine::session) fn take(&mut self, offer_id: u64) -> bool {
        let position = self.0.iter().position(|void| *void == offer_id);
        position.is_some_and(|index| self.0.remove(index).is_some())
    }
}

/// Compares the peer's offer with this side's own call with that peer, if it has one.
/// `None` means both sides mean the same call and the offer can be answered.
pub(in crate::engine::session) fn refusal_for(
    own: Option<CallKind>,
    theirs: CallKind,
) -> Option<Refusal> {
    match (own, theirs) {
        (None | Some(CallKind::Direct), CallKind::Direct) => None,
        (Some(CallKind::Room { hash: own }), CallKind::Room { hash: theirs }) if own == theirs => {
            None
        }
        (Some(CallKind::Room { .. }), CallKind::Direct) => Some(Refusal::Busy),
        (_, CallKind::Room { .. }) => Some(Refusal::NotInRoom),
    }
}

#[cfg(test)]
mod tests;
