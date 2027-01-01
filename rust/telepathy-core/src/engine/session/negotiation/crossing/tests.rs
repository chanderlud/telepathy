use super::*;
use crate::engine::session::messages::{AudioHeader, GoodbyeReason};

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
        for (local_key_sorts_first, expected) in [(true, sorting_first), (false, sorting_last)] {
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
    assert_eq!(offering.offer_id(), OWN_OFFER);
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
