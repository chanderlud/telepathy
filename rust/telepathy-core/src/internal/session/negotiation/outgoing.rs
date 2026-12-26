//! Negotiates an offer this side sends: slot reservation, the Hello and its
//! deadline, simultaneous dials and the peer's answer.

use super::{
    CallKind, HandshakeDispatch, Offering, OfferingStep, PENDING_OUTGOING_REPLACEMENT_GRACE,
    PendingOutgoingWait, Refusal, session_stopped_goodbye,
};
use crate::internal::Result;
use crate::internal::call::session_stopped_notice;
use crate::internal::call::slot::{CallSlotState, OutgoingSlotDecision, PendingDirectCallSlot};
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::error::{
    CallEndMessage, peer_busy_message, peer_goodbye_reason_message, peer_no_response_message,
    peer_not_accepted_message, peer_unexpected_message,
};
use crate::internal::media::EarlyCallState;
use crate::internal::messages::{GoodbyeReason, ProtocolMessage, RejectReason};
use crate::internal::room::RoomIdentity;
use crate::internal::session::Sessions;
use crate::internal::session::idle::{SessionIo, SessionStep, read_session_message};
use crate::internal::{HELLO_TIMEOUT, OFFER_ANSWER_MARGIN};
use crate::types::{CallState, Contact};
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use tokio::select;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until, timeout};
use tracing::{info, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::{sleep_until, timeout};

impl<C, H> Sessions<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Handles one protocol message received while awaiting `HelloAck` on an outgoing call.
    async fn handle_outgoing_hello_response(
        &self,
        io: &mut SessionIo<'_>,
        args: &OutgoingCallArgs<'_>,
        call_state: &mut EarlyCallState,
        pending_slot: &mut Option<PendingDirectCallSlot>,
        message: ProtocolMessage,
        offer: LiveOffer,
    ) -> Result<HelloResponse> {
        let is_in_room = args.room.is_some();
        let hello_deadline = offer.deadline;
        match message {
            ProtocolMessage::HelloAck { audio_header, .. } => {
                if !audio_header.is_valid() {
                    warn!(event = "invalid_audio_header_rejected");
                    io.send.enqueue(&ProtocolMessage::Reject {
                        offer_id: offer.offer_id,
                        reason: RejectReason::Declined,
                    })?;
                    return Ok(HelloResponse::EndedWith(peer_unexpected_message(
                        &args.contact.nickname,
                    )));
                };

                // Our own dial is about to replace this session through the collision
                // tiebreaker. Starting the call here would end it with the session, so
                // hold the answer until the dial lands (the offer is then re-driven on
                // the replacement, where the callee's answer carries over) or fails.
                if !is_in_room
                    && self
                        .winning_dial_in_flight(io.directory, args.contact.peer_id)
                        .await
                {
                    let peer = args.contact.peer_id;
                    info!(event = "hello_ack_held_for_winning_dial", peer.id = %peer);
                    let hung_up = select! {
                        _ = self.wait_for_winning_dial(io.directory, peer) => false,
                        _ = io.state.stop_session.cancelled() => false,
                        _ = self.call_slot.hang_up_requested(args.contact.peer_id) => true,
                    };
                    let replaced = io.state.stop_session.is_cancelled()
                        || !io.directory.is_current(peer, io.state.id).await;
                    if replaced {
                        _ = io.send.enqueue(&session_stopped_goodbye(io.state));
                        return Ok(HelloResponse::SessionStopped);
                    }
                    if hung_up {
                        _ = io.send.enqueue(&ProtocolMessage::goodbye());
                        return Ok(HelloResponse::EndedSilently);
                    }
                }

                call_state.remote_configuration = audio_header;
                match self
                    .perform_call_handshake_dispatch(
                        io,
                        pending_slot,
                        call_state.clone(),
                        args.room,
                        None,
                    )
                    .await?
                {
                    HandshakeDispatch::Completed | HandshakeDispatch::SessionLost => {
                        io.keep_alive.reset();
                        Ok(HelloResponse::Completed)
                    }
                    HandshakeDispatch::SessionStopped => Ok(HelloResponse::SessionStopped),
                }
            }
            ProtocolMessage::Goodbye { reason } => {
                // A session-stopped goodbye means the peer's session was torn down
                // mid-negotiation; in a dial glare its replacement session is already
                // on its way and re-drives the call, so give it the same brief window
                // the transport-error path gets before treating this as terminal.
                // A replaced peer has already established its replacement dial, which
                // can take far longer than that window to finish on this side over a
                // relay, so the offer waits for it until its own deadline.
                let replacement_deadline = match reason {
                    GoodbyeReason::SessionReplaced => Some(hello_deadline),
                    GoodbyeReason::SessionStopped => {
                        Some(Instant::now() + PENDING_OUTGOING_REPLACEMENT_GRACE)
                    }
                    _ => None,
                };
                let own_call = pending_slot
                    .as_ref()
                    .and_then(|slot| slot.release_snapshot());
                if let (Some(deadline), Some(own_call)) = (replacement_deadline, own_call) {
                    let wait = select! {
                                            wait = self.wait_for_pending_outgoing_replacement(
                    io.directory, args.contact.peer_id,
                                                io.state.id,
                                                own_call,
                                                deadline,
                                                true,
                                            ) => wait,
                                            _ = self.call_slot.hang_up_requested(args.contact.peer_id) => {
                                                info!(event = "end_call_notified_waiting_replacement");
                                                return Ok(HelloResponse::EndedSilently);
                                            }
                                            _ = io.state.stop_session.cancelled() => {
                                                info!(event = "session_stopped_waiting_replacement");
                                                return Ok(HelloResponse::SessionStopped);
                                            }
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
            // Simultaneous dial: both sides sent a Hello for the same call before receiving
            // the other's, and this side gives way ([`OfferingStep::AnswerTheirs`]). It accepts
            // the incoming Hello as if it were the callee, mirroring
            // negotiate_incoming_call's HelloAck path.
            ProtocolMessage::Hello {
                audio_header,
                offer_id: their_offer,
                ..
            } => {
                info!(event = "simultaneous_dial_detected_yielding");
                if !audio_header.is_valid() {
                    warn!(event = "invalid_audio_header_rejected");
                    io.send.enqueue(&ProtocolMessage::Reject {
                        offer_id: their_offer,
                        reason: RejectReason::Declined,
                    })?;
                    return Ok(HelloResponse::EndedWith(peer_unexpected_message(
                        &args.contact.nickname,
                    )));
                }
                call_state.remote_configuration = audio_header;
                // This side's own offer is dropped here. The peer ignores it when it sees
                // the answer to its own, and may still accept it when it withdrew its own
                // in the meantime.
                if !is_in_room {
                    io.void_offers.mark(offer.offer_id);
                }
                // Calling this peer is the user's consent to its offer, for as
                // long as this call lasts.
                if let Some(own_call) = pending_slot
                    .as_ref()
                    .and_then(|slot| slot.release_snapshot())
                {
                    io.directory
                        .accept_incoming(
                            args.contact.peer_id,
                            io.state.id,
                            their_offer,
                            Some(own_call),
                        )
                        .await?;
                }

                match self
                    .perform_call_handshake_dispatch(
                        io,
                        pending_slot,
                        call_state.clone(),
                        args.room,
                        Some(their_offer),
                    )
                    .await?
                {
                    HandshakeDispatch::Completed | HandshakeDispatch::SessionLost => {
                        io.keep_alive.reset();
                        Ok(HelloResponse::Completed)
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

    /// Negotiates an outgoing call when the local user starts a call via [`SessionState::start_call`].
    ///
    /// Sends `Hello`, awaits `HelloAck` under a (possibly ringtone-extended) timeout, and resolves
    /// simultaneous-dial collisions using the peer-id tiebreaker in [`should_keep_new_session`].
    pub(in crate::internal::session) async fn negotiate_outgoing_call(
        &self,
        io: &mut SessionIo<'_>,
        args: OutgoingCallArgs<'_>,
    ) -> Result<OutgoingNegotiationOutcome> {
        let peer = args.contact.peer_id;
        let call_slot = &self.call_slot;
        let is_in_room = args.room.is_some();
        let mut pending_slot = None;

        // Honor cancellation before acquiring any pending direct-call slot
        if io.state.stop_session.is_cancelled() {
            info!(event = "outgoing_call_cancelled_before_acquire");
            return Ok(OutgoingNegotiationOutcome::SessionStopped);
        } else if is_in_room {
            if call_slot.current() != CallSlotState::RoomCall {
                warn!(event = "outgoing_room_call_without_room_slot");
                return Ok(OutgoingNegotiationOutcome::CallEnded);
            }
        } else {
            match io
                .directory
                .reserve_outgoing(peer, io.state.id, io.state.stop_session.clone())
                .await?
            {
                OutgoingSlotDecision::SessionStopped => {
                    info!(event = "outgoing_call_cancelled_before_acquire");
                    return Ok(OutgoingNegotiationOutcome::SessionStopped);
                }
                // The call this start was for is over, which its end has reported, or the
                // replacement of this session re-drives it.
                OutgoingSlotDecision::StaleSession | OutgoingSlotDecision::Busy => {
                    info!(event = "outgoing_call_skipped_without_slot", peer.id = %peer);
                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                }
                OutgoingSlotDecision::Acquired(slot) => pending_slot = Some(slot),
            }
        }

        let response = match self.offer_call(io, &args, &mut pending_slot).await {
            // The candidate places the call, or its end reports the call's.
            Ok(HelloResponse::LeftToCandidate) => {
                return Ok(OutgoingNegotiationOutcome::SessionStopped);
            }
            // The session-error path ends the call, unless a collision replacement has
            // installed and re-drives it.
            Err(error) if error.is_session_critical() => return Err(error),
            response => response,
        };
        let (message, remote) = match &response {
            Err(error) => (CallEndMessage::from_error(error).into_string(), false),
            Ok(HelloResponse::EndedWith(message)) => (message.clone(), true),
            Ok(_) => session_stopped_notice(),
        };
        // The frontend hears of the end only after the slot is released, so it can place
        // the next call. A room leg holds no slot and ends without a report.
        if io
            .directory
            .release_pending(peer, io.state.id, &mut pending_slot)
            .await?
        {
            self.events
                .call_state(CallState::CallEnded(message, remote));
        }
        Ok(match response? {
            HelloResponse::Completed => OutgoingNegotiationOutcome::HandshakeComplete,
            HelloResponse::SessionStopped => OutgoingNegotiationOutcome::SessionStopped,
            _ => OutgoingNegotiationOutcome::CallEnded,
        })
    }

    /// Sends the offer and waits until it is answered or over. The caller releases a slot
    /// left in `pending_slot` and reports the end.
    async fn offer_call(
        &self,
        io: &mut SessionIo<'_>,
        args: &OutgoingCallArgs<'_>,
        pending_slot: &mut Option<PendingDirectCallSlot>,
    ) -> Result<HelloResponse> {
        let peer = args.contact.peer_id;
        let is_in_room = args.room.is_some();
        let other_ringtone = self.audio.custom_ringtone();
        let owner = pending_slot
            .as_ref()
            .and_then(|slot| slot.release_snapshot());
        let offer_id = io
            .directory
            .offers()
            .offer_for(owner.map(|owner| owner.generation));
        let Some(mut call_state) = self.early_state(io, peer, args.room, owner).await? else {
            info!(event = "outgoing_room_leg_without_room", peer.id = %peer);
            return Ok(HelloResponse::EndedSilently);
        };
        // The caller waits strictly longer than the callee's window, so the callee
        // normally decides expiry and says so. A ringtone extends it further: the
        // callee's window starts only once the whole Hello, ringtone included, arrived.
        let hello_timeout = HELLO_TIMEOUT
            + OFFER_ANSWER_MARGIN
            + if other_ringtone.is_some() {
                RINGTONE_TRANSFER_EXTENSION
            } else {
                Default::default()
            };
        let hello_end = io.send.enqueue(&ProtocolMessage::Hello {
            ringtone: other_ringtone,
            audio_header: call_state.capture.header().clone(),
            room_hash: args.room.map(|room| room.hash),
            offer_id,
        })?;
        info!(event = "outgoing_negotiation_waiting_hello_ack", peer.id = %peer, offer.id = offer_id);
        // One deadline per offer, set once its first Hello is written, which a large
        // ringtone or chat ahead of it can delay. A re-drive of the same offer on a
        // collision replacement keeps it from the start, and messages that keep the
        // negotiation going (KeepAlive in particular) never restart it.
        let mut hello_deadline = io.directory.offers().recorded_deadline(offer_id);
        let offering = Offering::new(
            CallKind::of_offer(args.room.map(|room| room.hash)),
            offer_id,
            self.runtime.peer_id().await < peer,
        );

        // Set when a Goodbye arrives mid-negotiation: a room teardown goodbye from the
        // previous generation can cross with a fresh join (end_call followed by an
        // immediate rejoin), so goodbyes no longer terminate the negotiation outright.
        // The peer's affirmative response (HelloAck/Hello) gets until this deadline to
        // arrive; only an elapsed deadline ends the negotiation silently.
        let mut room_goodbye_grace_deadline: Option<Instant> = None;

        loop {
            select! {
                _ = io.state.stop_session.cancelled() => {
                    info!(event = "session_stopped_waiting_hello_ack");
                    // Send the same replacement goodbye as the end_call branch so the callee
                    // keeps its prompt.
                    if io.state.was_replaced_by_outbound() {
                        _ = io.send.enqueue(&session_stopped_goodbye(io.state));
                    }
                    return Ok(HelloResponse::SessionStopped);
                }
                _ = async {
                    match room_goodbye_grace_deadline {
                        Some(deadline) => sleep_until(deadline).await,
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    // No affirmative response followed the goodbye(s): the peer is
                    // genuinely absent from this room, so end the leg silently exactly
                    // as an immediate goodbye did before.
                    info!(event = "room_goodbye_grace_elapsed", peer.id = %peer);
                    return Ok(HelloResponse::EndedSilently);
                }
                _ = self.call_slot.hang_up_requested(peer) => {
                    info!(event = "end_call_notified_waiting_hello_ack");
                    // When our own collision winner replaced this session, tell the callee
                    // so it keeps its prompt for the call re-driven on the replacement.
                    if io.state.was_replaced_by_outbound() {
                        _ = io.send.enqueue(&session_stopped_goodbye(io.state));
                    } else {
                        io.send.enqueue(&ProtocolMessage::Withdraw { offer_id })?;
                    }
                    return Ok(HelloResponse::EndedSilently);
                }
                _ = io.send.written(hello_end), if hello_deadline.is_none() => {
                    hello_deadline =
                        Some(io.directory.offers().deadline_for(offer_id, hello_timeout));
                }
                result = async {
                    let message = read_session_message(&mut io.buffered_message, io.recv);
                    match hello_deadline {
                        Some(deadline) => {
                            timeout(deadline.saturating_duration_since(Instant::now()), message)
                                .await
                        }
                        None => Ok(message.await),
                    }
                } => {
                    match result {
                        Err(_elapsed) => {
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
                        Ok(Err(error)) => return Err(error),
                        Ok(Ok(message)) => {
                            // In a double hang-up the peer's goodbye for the previous call
                            // crosses ours and can land here, ahead of the peer's answer to
                            // this Hello. A callee never answers a direct Hello with a plain
                            // goodbye, and a dialing peer withdraws its own offer only after
                            // its Hello, so a plain goodbye that comes first is that stale one.
                            let crossing_goodbye = io.state.observe_peer_message(&message);
                            if crossing_goodbye
                                && !is_in_room
                                && matches!(
                                    message,
                                    ProtocolMessage::Goodbye {
                                        reason: GoodbyeReason::None
                                    }
                                )
                            {
                                info!(event = "stale_call_goodbye_ignored", peer.id = %peer);
                                continue;
                            }
                            // Intercept room goodbyes before the handler: one may be a stale
                            // teardown goodbye from the previous room generation, so the
                            // negotiation waits out the grace deadline for an affirmative
                            // response instead of ending on the first goodbye.
                            if is_in_room
                                && matches!(message, ProtocolMessage::Goodbye { .. })
                            {
                                if room_goodbye_grace_deadline.is_none() {
                                    info!(event = "room_goodbye_during_negotiation_grace", peer.id = %peer);
                                    room_goodbye_grace_deadline = Some(
                                        Instant::now() + ROOM_GOODBYE_NEGOTIATION_GRACE,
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
                                    pending_slot,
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

    /// Applies what a message means to the offer this side is waiting on, when that is
    /// decided without the call itself: a stale answer, the peer's withdrawal of its own
    /// offer and an offer of the peer's that this side does not answer. Returns `None` for
    /// a message [`Self::handle_outgoing_hello_response`] handles.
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
                // A session that was replaced leaves a direct caller to its replacement,
                // as it does outside a negotiation, where the directory checks the
                // session before the slot answers Busy.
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
                if args.room.is_some() {
                    HelloResponse::EndedSilently
                } else {
                    // The peer offered a room, so it is in one.
                    HelloResponse::EndedWith(peer_busy_message(&args.contact.nickname))
                }
            }
        }))
    }
}

/// Per-call inputs for [`Sessions::negotiate_outgoing_call`].
pub(in crate::internal::session) struct OutgoingCallArgs<'a> {
    pub(in crate::internal::session) contact: &'a Contact,
    pub(in crate::internal::session) room: Option<RoomIdentity>,
}

/// The offer an outgoing negotiation is waiting on.
#[derive(Clone, Copy)]
struct LiveOffer {
    offer_id: u64,
    /// The caller's deadline. An offer still being written gets a full window from now.
    deadline: Instant,
}

/// How much longer a caller that sent a custom ringtone waits, so the callee
/// can receive the larger `Hello` before its own window starts.
const RINGTONE_TRANSFER_EXTENSION: Duration = Duration::from_secs(10);

/// Result of handling one message while awaiting `HelloAck` on an outgoing call.
enum HelloResponse {
    Completed,
    SessionStopped,
    /// A deferred candidate places the call once this session has gone.
    LeftToCandidate,
    /// The peer ended the call, with the message for the user.
    EndedWith(String),
    /// The user hung up, a room leg ended, or the replacement session places the call.
    EndedSilently,
    /// Keep waiting (e.g. `KeepAlive`, ignored room reject/busy, simultaneous-dial winner).
    Continue,
}

/// Outcome of [`Sessions::negotiate_outgoing_call`], mapped by [`Sessions::session_inner`].
pub(in crate::internal::session) enum OutgoingNegotiationOutcome {
    /// Handshake finished.
    HandshakeComplete,
    /// Call ended before handshake.
    CallEnded,
    /// Session was stopped during negotiation; exit session loop.
    SessionStopped,
}

impl OutgoingNegotiationOutcome {
    pub(in crate::internal::session) fn to_step(&self) -> SessionStep {
        match self {
            Self::SessionStopped => SessionStep::Stop,
            _ => SessionStep::LegFinished,
        }
    }
}

/// How long an outgoing room negotiation waits for an affirmative response after a
/// goodbye arrives mid-negotiation; covers teardown goodbyes from a previous room
/// generation crossing with an immediate rejoin.
const ROOM_GOODBYE_NEGOTIATION_GRACE: Duration = Duration::from_millis(500);
