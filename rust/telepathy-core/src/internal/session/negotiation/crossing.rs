//! What a session does with an offer from the peer when it has a call of its own with
//! that peer. The decision compares the kind of call and the room on both sides and
//! touches no transport, slot or clock, so both negotiations take it the same way.

use crate::internal::messages::{ProtocolMessage, RejectReason};
use std::collections::VecDeque;

/// The call an offer asks for. Two sides mean the same call when both are direct or
/// both name the same room hash. A room generation is local to its client and is never
/// compared with the peer's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::internal::session) enum CallKind {
    Direct,
    Room { hash: u64 },
}

impl CallKind {
    /// The kind of call a `Hello` with this room hash offers.
    pub(in crate::internal::session) fn of_offer(room_hash: Option<u64>) -> Self {
        room_hash.map_or(Self::Direct, |hash| Self::Room { hash })
    }
}

/// How a session answers an offer for another kind of call or another room. It is the
/// answer the same offer gets from a session with no negotiation running, so both users
/// see one result whether or not the offers crossed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::internal::session) enum Refusal {
    /// This side is in a room, so a direct caller hears that it is busy.
    Busy,
    /// The offer is for a room this side is not in.
    NotInRoom,
}

impl Refusal {
    pub(in crate::internal::session) fn answer(self, offer_id: u64) -> ProtocolMessage {
        match self {
            Self::Busy => ProtocolMessage::Busy { offer_id },
            Self::NotInRoom => ProtocolMessage::Reject {
                offer_id,
                reason: RejectReason::Declined,
            },
        }
    }
}

/// Compares the peer's offer with this side's own call with that peer, if it has one.
/// `None` means both sides mean the same call and the offer can be answered.
pub(in crate::internal::session) fn refusal_for(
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

/// A session that sent an offer and waits for the peer to answer it.
#[derive(Debug)]
pub(super) struct Offering {
    kind: CallKind,
    offer_id: u64,
    /// The lower public key gives way when two offers for the same call cross.
    yields: bool,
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
    /// gets the refusal, and this side's own ends now: a newer peer refuses it in the
    /// same way, and an older one either never answers it or accepts it and runs the
    /// call it meant itself ([`VoidOffers`]).
    DifferentCall { offer_id: u64, refusal: Refusal },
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

/// Offers of this side that can no longer start a call, although the peer may still
/// accept them: one this side dropped when it gave way to the peer's crossing offer, and
/// one it ended because the peer's crossing offer was for another call. The peer runs a
/// call on such an acceptance that this side is not in, so the acceptance is answered
/// with a goodbye.
#[derive(Debug, Default)]
pub(in crate::internal::session) struct VoidOffers(VecDeque<u64>);

impl VoidOffers {
    /// A peer has one live offer of this side to accept, so a few suffice.
    const REMEMBERED: usize = 4;

    pub(in crate::internal::session) fn mark(&mut self, offer_id: u64) {
        if self.0.len() == Self::REMEMBERED {
            self.0.pop_front();
        }
        self.0.push_back(offer_id);
    }

    /// Whether `offer_id` is void. It is forgotten then, because one goodbye ends the
    /// peer's call.
    pub(in crate::internal::session) fn take(&mut self, offer_id: u64) -> bool {
        let position = self.0.iter().position(|void| *void == offer_id);
        position.is_some_and(|index| self.0.remove(index).is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::messages::{AudioHeader, GoodbyeReason};

    const OWN_OFFER: u64 = 0x51a7_3c09_e4d2_66b1;
    const EARLIER_OWN_OFFER: u64 = 0x0c44_91fe_7a30_15d8;
    const THEIR_OFFER: u64 = 0x9be2_0d57_41c6_f3a4;
    const FAMILY_ROOM: u64 = 0x6d1f_a2b3_c4e5_0719;
    const WORK_ROOM: u64 = 0x12c9_77e0_5b3a_88f4;

    const DIRECT: CallKind = CallKind::Direct;
    const FAMILY: CallKind = CallKind::Room { hash: FAMILY_ROOM };
    const WORK: CallKind = CallKind::Room { hash: WORK_ROOM };

    fn audio_header() -> AudioHeader {
        AudioHeader {
            sample_rate: 48_000,
            codec_enabled: true,
            vbr: true,
            residual_bits: 5.0,
        }
    }

    fn offer(kind: CallKind) -> ProtocolMessage {
        ProtocolMessage::Hello {
            ringtone: None,
            audio_header: audio_header(),
            room_hash: match kind {
                CallKind::Direct => None,
                CallKind::Room { hash } => Some(hash),
            },
            offer_id: THEIR_OFFER,
        }
    }

    fn hello_ack(offer_id: u64) -> ProtocolMessage {
        ProtocolMessage::HelloAck {
            audio_header: audio_header(),
            offer_id,
        }
    }

    fn different_call(refusal: Refusal) -> OfferingStep {
        OfferingStep::DifferentCall {
            offer_id: THEIR_OFFER,
            refusal,
        }
    }

    /// Every pairing of the two sides' calls, for both key orders. Only two offers for
    /// the same call depend on the key order.
    #[test]
    fn a_crossed_offer_is_answered_only_when_both_sides_mean_the_same_call() {
        use OfferingStep::{AnswerTheirs, KeepWaiting};
        let not_in_room = different_call(Refusal::NotInRoom);
        let busy = different_call(Refusal::Busy);
        let cases = [
            // (own, theirs, this side sorts first, this side sorts last)
            (DIRECT, DIRECT, AnswerTheirs, KeepWaiting),
            (FAMILY, FAMILY, AnswerTheirs, KeepWaiting),
            (DIRECT, FAMILY, not_in_room, not_in_room),
            (FAMILY, DIRECT, busy, busy),
            (FAMILY, WORK, not_in_room, not_in_room),
            (WORK, FAMILY, not_in_room, not_in_room),
        ];
        for (own, theirs, sorting_first, sorting_last) in cases {
            for (local_key_sorts_first, expected) in [(true, sorting_first), (false, sorting_last)]
            {
                let offering = Offering::new(own, OWN_OFFER, local_key_sorts_first);
                assert_eq!(
                    offering.on_message(&offer(theirs)),
                    expected,
                    "own {own:?}, theirs {theirs:?}, sorts first {local_key_sorts_first}"
                );
            }
        }
    }

    /// Two apps taking this decision reach matching results: exactly one of them answers
    /// an offer for the same call, and each refuses an offer for another call.
    #[test]
    fn both_sides_of_a_crossing_reach_matching_decisions() {
        for own in [DIRECT, FAMILY, WORK] {
            for theirs in [DIRECT, FAMILY, WORK] {
                let here = Offering::new(own, OWN_OFFER, true).on_message(&offer(theirs));
                let there = Offering::new(theirs, THEIR_OFFER, false).on_message(&offer(own));
                let same_call = own == theirs;
                assert_eq!(
                    (here, there) == (OfferingStep::AnswerTheirs, OfferingStep::KeepWaiting),
                    same_call,
                    "own {own:?}, theirs {theirs:?}: {here:?} and {there:?}"
                );
                let refuses = |step| matches!(step, OfferingStep::DifferentCall { .. });
                assert_eq!(
                    refuses(here) && refuses(there),
                    !same_call,
                    "own {own:?}, theirs {theirs:?}: {here:?} and {there:?}"
                );
            }
        }
    }

    /// A session without a negotiation compares the same way. It has no offer of its own
    /// on the wire, so the key order plays no part.
    #[test]
    fn an_offer_outside_a_negotiation_gets_the_same_comparison() {
        let cases = [
            (None, DIRECT, None),
            (None, FAMILY, Some(Refusal::NotInRoom)),
            (Some(DIRECT), DIRECT, None),
            (Some(DIRECT), FAMILY, Some(Refusal::NotInRoom)),
            (Some(FAMILY), FAMILY, None),
            (Some(FAMILY), WORK, Some(Refusal::NotInRoom)),
            (Some(FAMILY), DIRECT, Some(Refusal::Busy)),
        ];
        for (own, theirs, expected) in cases {
            assert_eq!(
                refusal_for(own, theirs),
                expected,
                "own {own:?}, theirs {theirs:?}"
            );
        }
    }

    #[test]
    fn a_refusal_is_the_answer_an_idle_session_gives() {
        assert!(matches!(
            Refusal::Busy.answer(THEIR_OFFER),
            ProtocolMessage::Busy {
                offer_id: THEIR_OFFER
            }
        ));
        assert!(matches!(
            Refusal::NotInRoom.answer(THEIR_OFFER),
            ProtocolMessage::Reject {
                offer_id: THEIR_OFFER,
                reason: RejectReason::Declined,
            }
        ));
    }

    /// Answers and withdrawals reach only the offer they name, for a direct call and a
    /// room leg and for both key orders.
    #[test]
    fn a_message_reaches_only_the_offer_it_names() {
        let stale = OfferingStep::StaleAnswer {
            offer_id: EARLIER_OWN_OFFER,
        };
        let reject = |offer_id| ProtocolMessage::Reject {
            offer_id,
            reason: RejectReason::Unanswered,
        };
        let cases = [
            (hello_ack(OWN_OFFER), OfferingStep::Handle),
            (reject(OWN_OFFER), OfferingStep::Handle),
            (
                ProtocolMessage::Busy {
                    offer_id: OWN_OFFER,
                },
                OfferingStep::Handle,
            ),
            (hello_ack(EARLIER_OWN_OFFER), stale),
            (reject(EARLIER_OWN_OFFER), stale),
            (
                ProtocolMessage::Busy {
                    offer_id: EARLIER_OWN_OFFER,
                },
                stale,
            ),
            // The peer's offer ids are its own. One that happens to equal this side's
            // live offer id still names the peer's offer.
            (
                ProtocolMessage::Withdraw {
                    offer_id: THEIR_OFFER,
                },
                OfferingStep::PeerWithdrew {
                    offer_id: THEIR_OFFER,
                },
            ),
            (
                ProtocolMessage::Withdraw {
                    offer_id: OWN_OFFER,
                },
                OfferingStep::PeerWithdrew {
                    offer_id: OWN_OFFER,
                },
            ),
            (ProtocolMessage::KeepAlive, OfferingStep::Handle),
            (
                ProtocolMessage::Goodbye {
                    reason: GoodbyeReason::SessionReplaced,
                },
                OfferingStep::Handle,
            ),
        ];
        for own in [DIRECT, FAMILY] {
            for local_key_sorts_first in [true, false] {
                for (message, expected) in &cases {
                    let offering = Offering::new(own, OWN_OFFER, local_key_sorts_first);
                    assert_eq!(
                        offering.on_message(message),
                        *expected,
                        "own {own:?}, sorts first {local_key_sorts_first}, message {message:?}"
                    );
                }
            }
        }
    }

    /// The peer's crossing offer and its withdrawal leave this side's own offer waiting
    /// for its answer, whichever side would have given way.
    #[test]
    fn a_withdrawn_crossing_offer_leaves_the_live_offer_waiting() {
        let offering = Offering::new(DIRECT, OWN_OFFER, false);
        assert_eq!(
            offering.on_message(&offer(DIRECT)),
            OfferingStep::KeepWaiting
        );
        assert_eq!(
            offering.on_message(&ProtocolMessage::Withdraw {
                offer_id: THEIR_OFFER
            }),
            OfferingStep::PeerWithdrew {
                offer_id: THEIR_OFFER
            }
        );
        assert_eq!(
            offering.on_message(&hello_ack(OWN_OFFER)),
            OfferingStep::Handle
        );
    }

    /// A void offer is answered once, and only a void offer is.
    #[test]
    fn a_void_offer_is_remembered_until_it_is_answered() {
        let mut void = VoidOffers::default();
        assert!(!void.take(OWN_OFFER));
        void.mark(OWN_OFFER);
        assert!(!void.take(EARLIER_OWN_OFFER));
        assert!(void.take(OWN_OFFER));
        assert!(!void.take(OWN_OFFER), "one goodbye ends the peer's call");

        // The oldest gives way to a fifth.
        for offer_id in 1..=5 {
            void.mark(offer_id);
        }
        assert!(!void.take(1));
        assert!((2..=5).all(|offer_id| void.take(offer_id)));
    }
}
