use super::{HelloResponse, LiveOffer, OutgoingCallArgs, OutgoingLeg};
use crate::engine::Result;
use crate::engine::call::slot::{CallId, OwnOffer};
use crate::engine::error::{
    peer_busy_message, peer_goodbye_reason_message, peer_no_response_message,
};
use crate::engine::session::Sessions;
use crate::engine::session::idle::{SessionIo, send_withdrawals};
use crate::engine::session::messages::{GoodbyeReason, ProtocolMessage};
use crate::engine::session::negotiation::{
    CallKind, Offering, OfferingStep, Refusal, session_stopped_goodbye,
};
use crate::engine::{HELLO_TIMEOUT, OFFER_ANSWER_MARGIN};
use iroh::PublicKey;
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use tokio::select;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until};
use tracing::{info, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::sleep_until;

/// How much longer a caller that sent a custom ringtone waits, so the callee
/// can receive the larger `Hello` before its own window starts.
const RINGTONE_TRANSFER_EXTENSION: Duration = Duration::from_secs(10);

/// How long an outgoing negotiation waits for an answer after a goodbye that can be older
/// than its offer: one of the previous room generation that crosses an immediate rejoin, or
/// one with a reason for the direct call that both sides just ended.
const GOODBYE_GRACE: Duration = Duration::from_millis(500);

impl<H> Sessions<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Tells the callee what becomes of an offer that this session stops waiting on. An
    /// offer whose call is over is withdrawn, because the callee may ring for it or have
    /// answered it by now. Otherwise a session that a dial of the app's own replaced says
    /// so, and the callee keeps its prompt for the replacement.
    pub(super) fn leave_offer(
        &self,
        io: &mut SessionIo<'_>,
        peer: PublicKey,
        offer_id: u64,
        call: Option<CallId>,
    ) -> Result<()> {
        if call.is_some_and(|call| !self.call_slot.is_current(call)) {
            io.directory
                .withdrawn()
                .mark_sent(peer, offer_id, io.state.id);
            io.send.enqueue(&ProtocolMessage::Withdraw { offer_id })?;
        } else if io.state.was_replaced_by_outbound() {
            _ = io.send.enqueue(&session_stopped_goodbye(io.state));
        }
        Ok(())
    }

    /// Sends the offer and waits until it is answered or over. The caller ends a `call` that
    /// never became active.
    pub(super) async fn offer_call(
        &self,
        io: &mut SessionIo<'_>,
        args: &OutgoingCallArgs<'_>,
        call: Option<CallId>,
    ) -> Result<HelloResponse> {
        let peer = args.contact.peer_id;
        let room = args.leg.room();
        let is_in_room = room.is_some();
        let other_ringtone = self.audio.custom_ringtone();
        // A room leg makes an offer of its own.
        let own_offer = match call {
            Some(call) => self.call_slot.own_offer(call),
            None => Some(OwnOffer::new()),
        };
        // The user hung up before anything was sent.
        let Some(own_offer) = own_offer else {
            return Ok(HelloResponse::EndedSilently);
        };
        let offer_id = own_offer.id;
        let mut hello_deadline = own_offer.deadline;
        let mut call_state = match self.early_state(io, peer, room, call).await {
            Ok(Some(call_state)) => call_state,
            Ok(None) => {
                info!(event = "outgoing_room_leg_without_room", peer.id = %peer);
                return Ok(HelloResponse::EndedSilently);
            }
            Err(error) => {
                // The call ends here. The peer may still ring for the offer that an earlier
                // session sent, unless yet another session takes it over.
                if own_offer.sent && io.directory.is_current(peer, io.state.id).await {
                    io.directory.withdrawn().record(peer, offer_id);
                    send_withdrawals(io.send, io.directory, peer, io.state);
                }
                return Err(error);
            }
        };
        // The caller waits longer than the callee's window, so the callee normally
        // decides expiry. That window starts only once the whole Hello, ringtone
        // included, has arrived.
        let hello_timeout = HELLO_TIMEOUT
            + OFFER_ANSWER_MARGIN
            + if other_ringtone.is_some() {
                RINGTONE_TRANSFER_EXTENSION
            } else {
                Default::default()
            };
        // A withdrawal names an earlier offer, so the peer has to read it before this one.
        send_withdrawals(io.send, io.directory, peer, io.state);
        // The user may have hung up during the setup.
        if call.is_some_and(|call| !self.call_slot.sending_own_offer(call)) {
            info!(event = "outgoing_call_over_before_its_offer", peer.id = %peer);
            return Ok(HelloResponse::EndedSilently);
        }
        let hello_end = io.send.enqueue(&ProtocolMessage::Hello {
            ringtone: other_ringtone,
            audio_header: call_state.capture.header().clone(),
            room_hash: room.map(|room| room.hash),
            offer_id,
        })?;
        info!(event = "outgoing_negotiation_waiting_hello_ack", peer.id = %peer, offer.id = offer_id);
        // The deadline is set once the first Hello is written, which a large ringtone or
        // chat ahead of it can delay. A re-drive of the same offer keeps it.
        let offering = Offering::new(
            CallKind::of_offer(room.map(|room| room.hash)),
            offer_id,
            self.runtime.peer_id().await < peer,
        );

        let ended = async {
            match args.leg {
                OutgoingLeg::Direct(id) => self.call_slot.wait_until_over(id).await,
                OutgoingLeg::Room(room) => self.rooms.wait_until_ended(room).await,
            }
        };
        tokio::pin!(ended);

        // Set by the first goodbye in a room negotiation, which can come from the
        // previous room generation. The peer's answer has until this deadline to arrive.
        let mut room_goodbye_grace_deadline: Option<Instant> = None;
        // The last goodbye since one with a reason that the peer may have written for the
        // previous call. Without an answer to this offer by the deadline, it was the answer.
        let mut held_goodbye: Option<(GoodbyeReason, Instant)> = None;

        loop {
            select! {
                _ = io.state.stop_session.cancelled() => {
                    info!(event = "session_stopped_waiting_hello_ack");
                    // A block or a removed contact ends the call and stops the session.
                    self.leave_offer(io, peer, offer_id, call)?;
                    return Ok(HelloResponse::SessionStopped);
                }
                _ = reached(room_goodbye_grace_deadline) => {
                    // No answer followed the goodbye, so the peer is not in this room.
                    info!(event = "room_goodbye_grace_elapsed", peer.id = %peer);
                    return Ok(HelloResponse::EndedSilently);
                }
                reason = expired(held_goodbye) => {
                    info!(event = "held_goodbye_unanswered", peer.id = %peer, %reason);
                    // The goodbye can still be the one for the previous call, with the
                    // peer ringing for this offer or about to accept it.
                    _ = io.send.enqueue(&ProtocolMessage::Withdraw { offer_id });
                    io.void_offers.mark(offer_id);
                    return Ok(HelloResponse::EndedWith(peer_goodbye_reason_message(
                        &args.contact.nickname,
                        reason,
                    )));
                }
                _ = &mut ended => {
                    info!(event = "end_call_notified_waiting_hello_ack");
                    if is_in_room {
                        // The member may already have admitted us while its answer is in flight.
                        io.send.enqueue(&ProtocolMessage::Withdraw { offer_id })?;
                    } else {
                        self.leave_offer(io, peer, offer_id, call)?;
                    }
                    return Ok(HelloResponse::EndedSilently);
                }
                _ = io.send.written(hello_end), if hello_deadline.is_none() => {
                    hello_deadline = Some(match call {
                        Some(call) => self.call_slot.own_offer_deadline(call, hello_timeout),
                        None => Instant::now() + hello_timeout,
                    });
                }
                // A branch of its own, so that it is reached while the peer keeps a
                // message ready to read.
                _ = reached(hello_deadline) => {
                    warn!(
                        event = "hello_ack_timeout",
                        hello_timeout_ms = hello_timeout.as_millis() as u64,
                        peer.id = %args.contact.peer_id,
                        offer.id = offer_id
                    );
                    // Best effort: a callee whose prompt is somehow still open (a
                    // Hello delayed in transit) closes it as soon as it reads this.
                    _ = io.send.enqueue(&ProtocolMessage::Withdraw { offer_id });
                    return Ok(HelloResponse::EndedWith(peer_no_response_message(
                        &args.contact.nickname,
                    )));
                }
                result = io.recv.next() => {
                    match result {
                        Err(error) => {
                            // The call ends on a message that cannot be read, and the
                            // callee may still ring for the offer.
                            if !error.is_session_critical() {
                                _ = io.send.enqueue(&ProtocolMessage::Withdraw { offer_id });
                            }
                            return Err(error);
                        }
                        Ok(message) => {
                            // After both sides ended a call at once, the peer's goodbye
                            // for it can arrive here.
                            let crossing_goodbye = io.state.observe_peer_message(&message);
                            if !is_in_room
                                && let ProtocolMessage::Goodbye { reason } = message
                            {
                                // A callee never answers a direct Hello with a plain
                                // goodbye, and a dialing peer withdraws its offer only
                                // after its Hello, so this one is stale.
                                if crossing_goodbye && reason == GoodbyeReason::None {
                                    info!(event = "stale_call_goodbye_ignored", peer.id = %peer);
                                    continue;
                                }
                                // A callee whose setup fails answers with a reason, so
                                // only an answer that follows shows that such a goodbye
                                // is stale. Another goodbye is no answer and waits too.
                                if !reason.is_session_loss()
                                    && (crossing_goodbye || held_goodbye.is_some())
                                {
                                    info!(event = "call_goodbye_held_for_answer", peer.id = %peer, %reason);
                                    let deadline = held_goodbye.map_or_else(
                                        || Instant::now() + GOODBYE_GRACE,
                                        |(_, first_deadline)| first_deadline,
                                    );
                                    held_goodbye = Some((reason, deadline));
                                    continue;
                                }
                            }
                            // A goodbye may come from the previous room generation, so
                            // wait for an answer until the grace deadline.
                            if is_in_room
                                && matches!(message, ProtocolMessage::Goodbye { .. })
                            {
                                if room_goodbye_grace_deadline.is_none() {
                                    info!(event = "room_goodbye_during_negotiation_grace", peer.id = %peer);
                                    room_goodbye_grace_deadline = Some(
                                        Instant::now() + GOODBYE_GRACE,
                                    );
                                } else {
                                    info!(event = "room_goodbye_during_grace_window", peer.id = %peer);
                                }
                                continue;
                            }
                            if let Some(response) =
                                self.step_offering(io, args, &offering, &message).await?
                            {
                                if matches!(response, HelloResponse::Continue) {
                                    continue;
                                }
                                return Ok(response);
                            }
                            let live_offer = LiveOffer {
                                offer_id,
                                deadline: hello_deadline
                                    .unwrap_or_else(|| Instant::now() + hello_timeout),
                            };
                            let response = self
                                .handle_outgoing_hello_response(
                                    io,
                                    args,
                                    &mut call_state,
                                    call,
                                    message,
                                    live_offer,
                                )
                                .await?;
                            if !matches!(response, HelloResponse::Continue) {
                                return Ok(response);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Handles a message whose meaning the offers alone decide. Returns `None` for one
    /// that [`Self::handle_outgoing_hello_response`] handles.
    async fn step_offering(
        &self,
        io: &mut SessionIo<'_>,
        args: &OutgoingCallArgs<'_>,
        offering: &Offering,
        message: &ProtocolMessage,
    ) -> Result<Option<HelloResponse>> {
        let peer = args.contact.peer_id;
        Ok(Some(match offering.on_message(message) {
            OfferingStep::Handle | OfferingStep::AnswerTheirs => return Ok(None),
            // Every answer names its offer. One for an earlier offer (the callee answered
            // after this side had moved on) says nothing about the live one.
            OfferingStep::StaleAnswer { offer_id } => {
                info!(
                    event = "stale_offer_answer_ignored",
                    peer.id = %peer,
                    offer.id = offer_id,
                    live_offer.id = offering.offer_id()
                );
                // The peer accepted an offer this side had dropped, and now runs a call
                // this side is not in.
                if matches!(message, ProtocolMessage::HelloAck { .. })
                    && io.void_offers.take(offer_id)
                {
                    io.send.enqueue(&ProtocolMessage::goodbye())?;
                    // The peer may hang up on that call at the same moment.
                    io.state.expect_crossing_goodbye();
                }
                HelloResponse::Continue
            }
            OfferingStep::PeerWithdrew { offer_id } => {
                self.peer_withdrew_offer(io.directory, peer, offer_id);
                HelloResponse::Continue
            }
            OfferingStep::KeepWaiting => {
                info!(event = "simultaneous_dial_detected_winning");
                HelloResponse::Continue
            }
            OfferingStep::DifferentCall { offer_id, refusal } => {
                // A session that was replaced leaves a direct caller to its replacement.
                if refusal == Refusal::Busy && !io.directory.is_current(peer, io.state.id).await {
                    info!(event = "incoming_call_skipped_stale_session", peer.id = %peer);
                    return Ok(Some(HelloResponse::SessionStopped));
                }
                info!(event = "crossed_offer_refused", peer.id = %peer, offer.id = offer_id, ?refusal);
                io.send.enqueue(&refusal.answer(offer_id))?;
                // A peer that has left its own call by now would otherwise ring for this
                // offer or join its room.
                io.send.enqueue(&ProtocolMessage::Withdraw {
                    offer_id: offering.offer_id(),
                })?;
                io.void_offers.mark(offering.offer_id());
                if args.leg.room().is_some() {
                    HelloResponse::EndedSilently
                } else {
                    // The peer offered a room, so it is in one.
                    HelloResponse::EndedWith(peer_busy_message(&args.contact.nickname))
                }
            }
        }))
    }
}

/// Resolves at `deadline`, and never without one.
async fn reached(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

/// Resolves with the reason of a held goodbye at its deadline, and never without one.
async fn expired(held_goodbye: Option<(GoodbyeReason, Instant)>) -> GoodbyeReason {
    match held_goodbye {
        Some((reason, deadline)) => {
            sleep_until(deadline).await;
            reason
        }
        None => std::future::pending().await,
    }
}
