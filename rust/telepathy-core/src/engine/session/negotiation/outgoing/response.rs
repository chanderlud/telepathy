use super::{HelloResponse, LiveOffer, OutgoingCallArgs};
use crate::engine::Result;
use crate::engine::call::slot::CallId;
use crate::engine::error::{
    peer_busy_message, peer_goodbye_reason_message, peer_no_response_message,
    peer_not_accepted_message, peer_unexpected_message,
};
use crate::engine::media::EarlyCallState;
use crate::engine::session::Sessions;
use crate::engine::session::idle::{SessionIo, ringtone_is_within_limit};
use crate::engine::session::messages::{GoodbyeReason, ProtocolMessage, RejectReason};
use crate::engine::session::negotiation::{
    HandshakeDispatch, PENDING_OUTGOING_REPLACEMENT_GRACE, PendingOutgoingWait,
    session_stopped_goodbye,
};
use telepathy_audio::devices::AudioHost;
use tokio::select;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
use tracing::{info, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

impl<H> Sessions<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Handles one protocol message received while awaiting `HelloAck` on an outgoing call.
    pub(super) async fn handle_outgoing_hello_response(
        &self,
        io: &mut SessionIo<'_>,
        args: &OutgoingCallArgs<'_>,
        call_state: &mut EarlyCallState,
        call: Option<CallId>,
        message: ProtocolMessage,
        offer: LiveOffer,
    ) -> Result<HelloResponse> {
        let room = args.leg.room();
        let is_in_room = room.is_some();
        let hello_deadline = offer.deadline;
        match message {
            ProtocolMessage::HelloAck { audio_header, .. } => {
                if !audio_header.is_valid() {
                    warn!(event = "invalid_audio_header_rejected");
                    // The callee has started the call. It leaves when the offer it
                    // answered is withdrawn.
                    io.send.enqueue(&ProtocolMessage::Withdraw {
                        offer_id: offer.offer_id,
                    })?;
                    return Ok(HelloResponse::EndedWith(peer_unexpected_message(
                        &args.contact.nickname,
                    )));
                };

                // Our own dial is about to replace this session, and a call started here
                // would end with it. Hold the answer until the dial fails, or lands and
                // the offer is re-driven on the replacement.
                if let Some(call) = call
                    && self
                        .winning_dial_in_flight(io.directory, args.contact.peer_id)
                        .await
                {
                    let peer = args.contact.peer_id;
                    info!(event = "hello_ack_held_for_winning_dial", peer.id = %peer);
                    select! {
                        _ = self.wait_for_winning_dial(io.directory, peer) => {}
                        _ = io.state.stop_session.cancelled() => {}
                        // The handshake below tells the peer, which is in the call.
                        _ = self.call_slot.wait_until_over(call) => {}
                    }
                    if io
                        .leaves_call_to_another_session(&self.call_slot, peer, call)
                        .await
                    {
                        _ = io.send.enqueue(&session_stopped_goodbye(io.state));
                        return Ok(HelloResponse::SessionStopped);
                    }
                }

                call_state.remote_configuration = audio_header;
                match self
                    .perform_call_handshake_dispatch(io, call, call_state.clone(), room, None)
                    .await?
                {
                    HandshakeDispatch::Completed | HandshakeDispatch::SessionLost => {
                        // A user who hung up before the call started was reported by a goodbye.
                        io.directory.withdrawn().mark_sent(
                            args.contact.peer_id,
                            offer.offer_id,
                            io.state.id,
                        );
                        io.keep_alive.reset();
                        Ok(HelloResponse::Completed)
                    }
                    HandshakeDispatch::OfferWithdrawn => Ok(HelloResponse::Continue),
                    HandshakeDispatch::SessionStopped => Ok(HelloResponse::SessionStopped),
                }
            }
            ProtocolMessage::Goodbye { reason } => {
                // After a collision the replacement of a stopped session is usually on
                // its way and re-drives the call, so give it a moment. A replaced peer
                // has already established its dial, which can take far longer to finish
                // on this side over a relay, so the offer waits for it until its own
                // deadline.
                let replacement_deadline = match reason {
                    GoodbyeReason::SessionReplaced => Some(hello_deadline),
                    GoodbyeReason::SessionStopped => {
                        Some(Instant::now() + PENDING_OUTGOING_REPLACEMENT_GRACE)
                    }
                    _ => None,
                };
                if let (Some(deadline), Some(call)) = (replacement_deadline, call) {
                    let wait = select! {
                        // The wait ends with the call too, so the hang-up is checked first.
                        biased;
                        _ = self.call_slot.wait_until_over(call) => {
                            info!(event = "end_call_notified_waiting_replacement");
                            return Ok(HelloResponse::EndedSilently);
                        }
                        _ = io.state.stop_session.cancelled() => {
                            info!(event = "session_stopped_waiting_replacement");
                            return Ok(HelloResponse::SessionStopped);
                        }
                        wait = self.wait_for_pending_outgoing_replacement(
                            io.directory,
                            args.contact.peer_id,
                            io.state.id,
                            call,
                            deadline,
                            true,
                        ) => wait,
                    };
                    match wait {
                        PendingOutgoingWait::Replaced => {
                            info!(event = "goodbye_superseded_by_replacement", peer.id = %args.contact.peer_id);
                            return Ok(HelloResponse::EndedSilently);
                        }
                        PendingOutgoingWait::CandidateRegistered => {
                            info!(event = "goodbye_preserved_for_candidate", peer.id = %args.contact.peer_id);
                            return Ok(HelloResponse::LeftToCandidate);
                        }
                        PendingOutgoingWait::Elapsed => {}
                    }
                }
                Ok(HelloResponse::EndedWith(peer_goodbye_reason_message(
                    &args.contact.nickname,
                    reason,
                )))
            }
            // Peer-level rejection ends only this room negotiation; other peers remain connected.
            ProtocolMessage::Reject { .. } | ProtocolMessage::Busy { .. } if is_in_room => {
                info!(event = "room_peer_rejected_or_busy_during_negotiation");
                Ok(HelloResponse::EndedSilently)
            }
            ProtocolMessage::Reject {
                reason: RejectReason::Declined,
                ..
            } => {
                info!(event = "call_not_accepted");
                Ok(HelloResponse::EndedWith(peer_not_accepted_message(
                    &args.contact.nickname,
                )))
            }
            ProtocolMessage::Reject {
                reason: RejectReason::Unanswered,
                ..
            } => {
                info!(event = "call_offer_unanswered", peer.id = %args.contact.peer_id);
                Ok(HelloResponse::EndedWith(peer_no_response_message(
                    &args.contact.nickname,
                )))
            }
            ProtocolMessage::Busy { .. } => {
                info!(event = "call_peer_busy");
                Ok(HelloResponse::EndedWith(peer_busy_message(
                    &args.contact.nickname,
                )))
            }
            ProtocolMessage::KeepAlive => Ok(HelloResponse::Continue),
            // The peer wrote these during the previous call, before it read this side's
            // goodbye.
            ProtocolMessage::Chat { .. }
            | ProtocolMessage::Video { .. }
            | ProtocolMessage::AudioConfig { .. } => {
                if io.state.unexpected_messages.may_log() {
                    info!(event = "stale_call_message_ignored", peer.id = %args.contact.peer_id);
                }
                Ok(HelloResponse::Continue)
            }
            // Both sides sent a Hello for the same call, and this side gives way
            // ([`OfferingStep::AnswerTheirs`]) by answering as the callee.
            ProtocolMessage::Hello {
                audio_header,
                offer_id: their_offer,
                ringtone,
                ..
            } => {
                // The peer hung up on it already, on a connection that waits behind this one.
                // It answers this side's offer then.
                let known = io.directory.incoming_offers();
                if known
                    .receive(args.contact.peer_id, their_offer)
                    .is_withdrawn()
                {
                    info!(
                        event = "crossed_offer_already_withdrawn",
                        offer.id = their_offer
                    );
                    return Ok(HelloResponse::Continue);
                }
                info!(event = "simultaneous_dial_detected_yielding");
                if !audio_header.is_valid() || !ringtone_is_within_limit(&ringtone) {
                    warn!(event = "invalid_crossed_offer_rejected");
                    io.send.enqueue(&ProtocolMessage::Reject {
                        offer_id: their_offer,
                        reason: RejectReason::Declined,
                    })?;
                    return Ok(HelloResponse::EndedWith(peer_unexpected_message(
                        &args.contact.nickname,
                    )));
                }
                call_state.remote_configuration = audio_header;
                // The peer ignores this side's own offer once it sees the answer, but may
                // still accept it if it withdrew its own in the meantime.
                if !is_in_room {
                    io.void_offers.mark(offer.offer_id);
                }

                match self
                    .perform_call_handshake_dispatch(
                        io,
                        call,
                        call_state.clone(),
                        room,
                        Some(their_offer),
                    )
                    .await?
                {
                    HandshakeDispatch::Completed | HandshakeDispatch::SessionLost => {
                        io.keep_alive.reset();
                        Ok(HelloResponse::Completed)
                    }
                    HandshakeDispatch::OfferWithdrawn => {
                        // The peer answers this side's offer then, so it is good again.
                        io.void_offers.take(offer.offer_id);
                        Ok(HelloResponse::Continue)
                    }
                    HandshakeDispatch::SessionStopped => Ok(HelloResponse::SessionStopped),
                }
            }
            message if is_in_room => {
                if io.state.unexpected_messages.may_log() {
                    warn!(event = "room_hello_ack_flow_unexpected_message", ?message);
                }
                Ok(HelloResponse::EndedSilently)
            }
            message => {
                if io.state.unexpected_messages.may_log() {
                    warn!(event = "hello_ack_flow_unexpected_message", ?message);
                }
                Ok(HelloResponse::EndedWith(peer_unexpected_message(
                    &args.contact.nickname,
                )))
            }
        }
    }
}
