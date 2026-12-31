use super::IncomingCallArgs;
use crate::engine::Result;
use crate::engine::call::slot::{CallId, CallSlotState, IncomingClaim, PendingAnswer, PromptOffer};
use crate::engine::directory::{IncomingReservation, OfferOver};
use crate::engine::session::Sessions;
use crate::engine::session::idle::SessionIo;
use crate::engine::session::messages::{ProtocolMessage, RejectReason};
use crate::engine::session::negotiation::{CallKind, refusal_for};
use iroh::endpoint::VarInt;
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
#[cfg(not(target_family = "wasm"))]
use tokio::time::timeout;
use tracing::info;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::timeout;

/// How long a call offer waits for the active call with the same peer on a replaced
/// session to end before answering Busy.
const SUPERSEDED_CALL_RELEASE_TIMEOUT: Duration = Duration::from_secs(2);

impl<H> Sessions<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Claims what a validated `Hello` asks for, or answers it if that is not to be had.
    pub(super) async fn claim_offer(
        &self,
        io: &mut SessionIo<'_>,
        args: &IncomingCallArgs<'_>,
        mut ringtone: Option<Vec<u8>>,
    ) -> Result<ClaimedOffer> {
        let peer = args.contact.peer_id;
        let offer_id = args.offer_id;
        let declined = ProtocolMessage::Reject {
            offer_id,
            reason: RejectReason::Declined,
        };
        if args.peer_room_hash.is_some() {
            let offer = io.directory.incoming_offers().receive(peer, offer_id);
            if let Some(over) = offer.over(args.offer_deadline) {
                return refuse_over(io, args, over);
            }
            // A direct offer is left to the slot, which answers Busy for a room as for
            // any other call, once the directory has checked this session.
            let own = args.room.map(|room| CallKind::Room { hash: room.hash });
            let Some(refusal) = refusal_for(own, CallKind::of_offer(args.peer_room_hash)) else {
                return Ok(ClaimedOffer::Room);
            };
            info!(event = "room_call_rejected_not_in_room");
            io.send.enqueue(&refusal.answer(offer_id))?;
            return Ok(ClaimedOffer::Refused);
        }
        let offer = PromptOffer {
            offer_id,
            deadline: args.offer_deadline,
        };
        let mut waited = false;
        loop {
            // The directory checks that this session is current and claims the slot in one
            // turn, so a replacement cannot become current between the two.
            let claim = match io
                .directory
                .reserve_incoming(peer, io.state.id, offer, ringtone)
                .await
            {
                IncomingReservation::Claimed(claim) => claim,
                // A session that was replaced or drained must not act on anything it
                // reads. A replacement closes this connection. Without one nothing else
                // would.
                IncomingReservation::Stale { absent } => {
                    info!(event = "incoming_call_skipped_stale_session", peer.id = %peer);
                    if absent {
                        io.connection.close(VarInt::from_u32(0), &[]);
                    }
                    return Ok(ClaimedOffer::StaleSession);
                }
            };
            match claim {
                IncomingClaim::Prompting {
                    call,
                    outcome,
                    transferred,
                } => {
                    if transferred {
                        info!(event = "accept_prompt_transferred", peer.id = %peer);
                    }
                    return Ok(ClaimedOffer::Prompting(call, outcome));
                }
                // The user accepted this same offer on a session that a dial collision
                // replaced.
                IncomingClaim::Accepted(call) => {
                    info!(event = "accepted_answer_transferred", peer.id = %peer);
                    return Ok(ClaimedOffer::Accepted(call.take()));
                }
                IncomingClaim::Crossed(call) => {
                    info!(event = "incoming_offer_crossed_own_call", peer.id = %peer);
                    return Ok(ClaimedOffer::Crossed(call));
                }
                IncomingClaim::Paused => {
                    info!(event = "accept_prompt_paused_for_peer", peer.id = %peer);
                    io.send.enqueue(&declined)?;
                    return Ok(ClaimedOffer::Refused);
                }
                IncomingClaim::Over(over) => return refuse_over(io, args, over),
                // An active call with this same peer runs on a session that this one
                // replaced, and ends with it. Wait for that instead of answering the
                // re-driven offer with Busy.
                IncomingClaim::Busy {
                    owner,
                    ringtone: unused,
                } if !waited
                    && owner.state == CallSlotState::ActiveDirect
                    && owner.direct_peer == Some(peer) =>
                {
                    info!(event = "incoming_call_waiting_for_superseded_call", peer.id = %peer);
                    let changed = self.call_slot.wait_for_change(owner);
                    _ = timeout(SUPERSEDED_CALL_RELEASE_TIMEOUT, changed).await;
                    waited = true;
                    ringtone = unused;
                }
                IncomingClaim::Busy { .. } => {
                    info!(event = "call_busy_sent_call_already_active");
                    io.send.enqueue(&ProtocolMessage::Busy { offer_id })?;
                    return Ok(ClaimedOffer::Refused);
                }
            }
        }
    }
}

/// What a peer's `Hello` got.
pub(super) enum ClaimedOffer {
    /// The peer offers the room the user is in, which needs no answer from the user.
    Room,
    Prompting(CallId, PendingAnswer),
    /// The user already accepted this offer on another session.
    Accepted(CallId),
    /// The user called this peer, which accepts its offer.
    Crossed(CallId),
    /// The caller has its answer.
    Refused,
    /// The offer was over before this session read it, so there was nothing to negotiate.
    Over,
    /// This session is no longer the current one for the peer.
    StaleSession,
}

/// Answers an offer that is over already, unless the caller itself withdrew it.
fn refuse_over(
    io: &mut SessionIo<'_>,
    args: &IncomingCallArgs<'_>,
    over: OfferOver,
) -> Result<ClaimedOffer> {
    let peer = args.contact.peer_id;
    let offer_id = args.offer_id;
    let reason = match over {
        OfferOver::Withdrawn => {
            info!(event = "incoming_offer_withdrawn_discarded", peer.id = %peer, offer.id = offer_id);
            return Ok(ClaimedOffer::Over);
        }
        OfferOver::Declined => {
            info!(event = "incoming_offer_already_declined", peer.id = %peer, offer.id = offer_id);
            RejectReason::Declined
        }
        OfferOver::Expired => {
            info!(event = "incoming_offer_expired_discarded", peer.id = %peer, offer.id = offer_id);
            RejectReason::Unanswered
        }
    };
    io.send
        .enqueue(&ProtocolMessage::Reject { offer_id, reason })?;
    Ok(ClaimedOffer::Over)
}
