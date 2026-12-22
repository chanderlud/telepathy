//! Negotiates an offer this side sends: slot reservation, the Hello and its
//! deadline, simultaneous dials and the peer's answer.

use super::{
    HandshakeDispatch, PENDING_OUTGOING_REPLACEMENT_GRACE, PendingOutgoingWait,
    send_session_stopped_goodbye,
};
use crate::internal::Result;
use crate::internal::call::slot::{CallSlotState, OutgoingSlotDecision, PendingDirectCallSlot};
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::directory::SessionRelation;
use crate::internal::error::{
    CALL_END_ALREADY_ACTIVE, CallEndMessage, peer_busy_message, peer_goodbye_reason_message,
    peer_no_response_message, peer_not_accepted_message, peer_unexpected_message,
};
use crate::internal::media::EarlyCallState;
use crate::internal::messages::{GoodbyeReason, ProtocolMessage, RejectReason};
use crate::internal::room::RoomIdentity;
use crate::internal::session::Sessions;
use crate::internal::session::idle::{SessionIo, read_session_message};
use crate::internal::session::write_message;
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
        // Every answer names its offer. One for an earlier offer (the callee answered
        // after this side had moved on) says nothing about the live one.
        if let Some(answered) = message.answered_offer()
            && answered != offer.offer_id
        {
            info!(
                event = "stale_offer_answer_ignored",
                peer.id = %args.contact.peer_id,
                offer.id = answered,
                live_offer.id = offer.offer_id
            );
            return Ok(HelloResponse::Continue);
        }
        match message {
            ProtocolMessage::HelloAck { audio_header, .. } => {
                if !audio_header.is_valid() {
                    warn!(event = "invalid_audio_header_rejected");
                    write_message(
                        io.send,
                        &ProtocolMessage::Reject {
                            offer_id: offer.offer_id,
                            reason: RejectReason::Declined,
                        },
                    )
                    .await?;
                    return Ok(HelloResponse::EndedSilently);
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
                        send_session_stopped_goodbye(io.send, io.state).await;
                        io.directory
                            .release_pending(peer, io.state.id, pending_slot)
                            .await?;
                        return Ok(HelloResponse::SessionStopped);
                    }
                    if hung_up {
                        _ = write_message(io.send, &ProtocolMessage::goodbye()).await;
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
                if let Some(deadline) = replacement_deadline {
                    let wait = select! {
                                            wait = self.wait_for_pending_outgoing_replacement(
                    io.directory, args.contact.peer_id,
                                                io.state.id,
                                                deadline,
                                            ) => wait,
                                            _ = self.call_slot.hang_up_requested(args.contact.peer_id) => {
                                                info!(event = "end_call_notified_waiting_replacement");
                                                return Ok(HelloResponse::EndedSilently);
                                            }
                                            _ = io.state.stop_session.cancelled() => {
                                                info!(event = "session_stopped_waiting_replacement");
                                                io.directory.release_pending(args.contact.peer_id,
                                                    io.state.id,
                                                    pending_slot,
                                                )
                                                .await?;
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
                            io.directory
                                .claim_terminal_resolution(args.contact.peer_id, io.state.id)
                                .await;
                            return Ok(HelloResponse::SessionStopped);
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
            // Simultaneous dial: both sides sent Hello before receiving the other's. The lower peer-id
            // yields and accepts the incoming Hello as if it were the callee.
            ProtocolMessage::Hello {
                audio_header,
                offer_id: their_offer,
                ..
            } => {
                // We are the lower peer -> we lose the tiebreaker -> accept their Hello here
                // (mirrors negotiate_incoming_call's HelloAck path). Otherwise, we win and keep
                // waiting for their HelloAck.
                if self.runtime.peer_id().await < args.contact.peer_id {
                    info!(event = "simultaneous_dial_detected_yielding");
                    if !audio_header.is_valid() {
                        warn!(event = "invalid_audio_header_rejected");
                        write_message(
                            io.send,
                            &ProtocolMessage::Reject {
                                offer_id: their_offer,
                                reason: RejectReason::Declined,
                            },
                        )
                        .await?;
                        Ok(HelloResponse::EndedSilently)
                    } else {
                        call_state.remote_configuration = audio_header;
                        write_message(
                            io.send,
                            &ProtocolMessage::HelloAck {
                                audio_header: call_state.local_configuration.clone(),
                                offer_id: their_offer,
                            },
                        )
                        .await?;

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
                } else {
                    info!(event = "simultaneous_dial_detected_winning");
                    Ok(HelloResponse::Continue)
                }
            }
            message if is_in_room => {
                warn!(event = "room_hello_ack_flow_unexpected_message", ?message);
                Ok(HelloResponse::EndedSilently)
            }
            message => {
                warn!(event = "hello_ack_flow_unexpected_message", ?message);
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
                OutgoingSlotDecision::StaleSession => {
                    // `start_call` notified this session just before a collision replaced
                    // it. The replacement re-arms the pending outgoing call and connects it,
                    // so reporting "already active" from here would contradict that call.
                    let snapshot = call_slot.snapshot()?;
                    if snapshot.state == CallSlotState::PendingOutgoing
                        && snapshot.direct_peer == Some(peer)
                        && io.directory.relation(peer, io.state.id).await
                            == SessionRelation::Replaced
                    {
                        info!(event = "outgoing_call_left_to_replacement", peer.id = %peer);
                        return Ok(OutgoingNegotiationOutcome::CallEnded);
                    }
                    info!(event = "outgoing_call_skipped_stale_session", peer.id = %peer);
                    let message = CallEndMessage::from_text(CALL_END_ALREADY_ACTIVE);
                    self.events
                        .call_state(CallState::CallEnded(message.into_string(), true));
                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                }
                OutgoingSlotDecision::Acquired(slot) => pending_slot = Some(slot),
                OutgoingSlotDecision::Busy => {
                    warn!(event = "call_slot_busy_outgoing", peer.id = %peer);
                    let message = CallEndMessage::from_text(CALL_END_ALREADY_ACTIVE);
                    self.events
                        .call_state(CallState::CallEnded(message.into_string(), true));
                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                }
            }
        }

        let other_ringtone = self.audio.load_ringtone().await;
        let offer_id = io.directory.offers().offer_for(
            pending_slot
                .as_ref()
                .and_then(|slot| slot.release_snapshot())
                .map(|snapshot| snapshot.generation),
        );
        let mut call_state = match self.calls.setup(&self.rooms, peer).await {
            Ok(state) => state,
            Err(error) => {
                io.directory
                    .release_pending(peer, io.state.id, &mut pending_slot)
                    .await?;
                // Terminal state only after the slot is released, so a frontend that
                // reacts to it can place the next call.
                let message = CallEndMessage::from_error(&error);
                self.events
                    .call_state(CallState::CallEnded(message.into_string(), false));
                return Err(error);
            }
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
        write_message(
            io.send,
            &ProtocolMessage::Hello {
                ringtone: other_ringtone,
                audio_header: call_state.local_configuration.clone(),
                room_hash: args.room.map(|room| room.hash),
                offer_id,
            },
        )
        .await?;
        info!(event = "outgoing_negotiation_waiting_hello_ack", peer.id = %peer, offer.id = offer_id);
        // One deadline per offer, from its first Hello write: a re-drive of the same
        // offer on a collision replacement keeps it, and messages that keep the
        // negotiation going (KeepAlive in particular) never restart it.
        let hello_deadline = io.directory.offers().deadline_for(offer_id, hello_timeout);
        let live_offer = LiveOffer {
            offer_id,
            deadline: hello_deadline,
        };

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
                        send_session_stopped_goodbye(io.send, io.state).await;
                    }
                    io.directory.release_pending(peer,
                        io.state.id,
                        &mut pending_slot,
                    )
                    .await?;
                    return Ok(OutgoingNegotiationOutcome::SessionStopped);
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
                    io.directory.release_pending(peer,
                        io.state.id,
                        &mut pending_slot,
                    )
                    .await?;
                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                }
                _ = call_slot.hang_up_requested(peer) => {
                    info!(event = "end_call_notified_waiting_hello_ack");
                    // When our own collision winner replaced this session, tell the callee
                    // so it keeps its prompt for the call re-driven on the replacement.
                    if io.state.was_replaced_by_outbound() {
                        send_session_stopped_goodbye(io.send, io.state).await;
                    } else {
                        write_message(io.send, &ProtocolMessage::Withdraw { offer_id }).await?;
                    }
                    io.directory.release_pending(peer,
                        io.state.id,
                        &mut pending_slot,
                    )
                    .await?;
                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                }
                result = timeout(
                    hello_deadline.saturating_duration_since(Instant::now()),
                    read_session_message(&mut io.buffered_message, io.recv),
                ) => {
                    match result {
                        Err(_elapsed) => {
                            warn!(
                                event = "hello_ack_timeout",
                                hello_timeout_ms = hello_timeout.as_millis() as u64,
                                peer.id = %args.contact.peer_id,
                                offer.id = offer_id
                            );
                            io.directory.release_pending(peer,
                                io.state.id,
                                &mut pending_slot,
                            )
                            .await?;
                            // Best effort: a callee whose prompt is somehow still open (a
                            // Hello delayed in transit) closes it as soon as it reads this.
                            _ = write_message(io.send, &ProtocolMessage::Withdraw { offer_id }).await;
                            if !is_in_room {
                                let message = CallEndMessage::from_text(peer_no_response_message(
                                    &args.contact.nickname,
                                ));
                                self.events.call_state(CallState::CallEnded(message.into_string(), true));
                            }
                            return Ok(OutgoingNegotiationOutcome::CallEnded);
                        }
                        Ok(Err(error)) => {
                            // critical transport errors terminalize through the
                            // session-error path, which emits CallEnded for a still-pending
                            // call (or skips it when a collision replacement has
                            // installed); releasing here would race ahead of both
                            if !error.is_session_critical() {
                                io.directory.release_pending(peer,
                                    io.state.id,
                                    &mut pending_slot,
                                )
                                .await?;
                            }
                            return Err(error);
                        }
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
                            match self
                                .handle_outgoing_hello_response(
                                    io,
                                    &args,
                                    &mut call_state,
                                    &mut pending_slot,
                                    message,
                                    live_offer,
                                )
                                .await?
                            {
                                HelloResponse::Completed => {
                                    return Ok(OutgoingNegotiationOutcome::HandshakeComplete);
                                }
                                HelloResponse::SessionStopped => {
                                    return Ok(OutgoingNegotiationOutcome::SessionStopped);
                                }
                                HelloResponse::EndedWith(message) => {
                                    io.directory.release_pending(peer,
                                        io.state.id,
                                        &mut pending_slot,
                                    )
                                    .await?;
                                    self.events.call_state(CallState::CallEnded(message, true));
                                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                                }
                                HelloResponse::EndedSilently => {
                                    io.directory.release_pending(peer,
                                        io.state.id,
                                        &mut pending_slot,
                                    )
                                    .await?;
                                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                                }
                                HelloResponse::Continue => continue,
                            }
                        }
                    }
                }
            }
        }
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
    /// The caller's deadline, fixed at the offer's first `Hello` write.
    deadline: Instant,
}

/// How much longer a caller that sent a custom ringtone waits, so the callee
/// can receive the larger `Hello` before its own window starts.
const RINGTONE_TRANSFER_EXTENSION: Duration = Duration::from_secs(10);

/// Result of handling one message while awaiting `HelloAck` on an outgoing call.
enum HelloResponse {
    Completed,
    SessionStopped,
    EndedWith(String),
    /// End the outgoing negotiation without notifying call ended (slot cleanup only).
    EndedSilently,
    /// Keep waiting (e.g. `KeepAlive`, ignored room reject/busy, simultaneous-dial winner).
    Continue,
}

/// Outcome of [`Sessions::negotiate_outgoing_call`], mapped by [`Sessions::session_inner`].
pub(in crate::internal::session) enum OutgoingNegotiationOutcome {
    /// Handshake finished; session loop continues (`Ok(true)`).
    HandshakeComplete,
    /// Call ended before handshake; session loop continues (`Ok(true)`).
    CallEnded,
    /// Session was stopped during negotiation; exit session loop (`Ok(false)`).
    SessionStopped,
}

impl OutgoingNegotiationOutcome {
    pub(in crate::internal::session) fn to_outcome(&self) -> bool {
        !matches!(self, Self::SessionStopped)
    }
}

/// How long an outgoing room negotiation waits for an affirmative response after a
/// goodbye arrives mid-negotiation; covers teardown goodbyes from a previous room
/// generation crossing with an immediate rejoin.
const ROOM_GOODBYE_NEGOTIATION_GRACE: Duration = Duration::from_millis(500);
