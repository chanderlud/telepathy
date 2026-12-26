//! Negotiates an offer the peer sent: slot reservation, the accept prompt
//! and its continuity across collisions, and the answer.

use super::{
    CallKind, HandshakeDispatch, Refusal, abort_negotiation_session_stopped, refusal_for,
    session_stopped_goodbye,
};
use crate::internal::call::session_stopped_notice;
use crate::internal::call::slot::{CallSlotState, IncomingSlotDecision, PendingDirectCallSlot};
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::directory::{AcceptPromptGuard, HeldCall, IncomingReservation, PromptOffer};
use crate::internal::error::{CALL_END_TIMEOUT, CallEndMessage};
use crate::internal::media::EarlyCallState;
use crate::internal::messages::{AudioHeader, GoodbyeReason, ProtocolMessage, RejectReason};
use crate::internal::room::RoomIdentity;
use crate::internal::session::idle::{SessionIo, SessionStep};
use crate::internal::session::{ControlReader, Sessions, StartPermitUse};
use crate::internal::{HELLO_TIMEOUT, Result};
use crate::types::{CallState, Contact};
use iroh::PublicKey;
use iroh::endpoint::VarInt;
use std::sync::Arc;
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::Notify;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until, timeout};
use tracing::{error, info, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::{sleep_until, timeout};

impl<C, H> Sessions<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Decides how to claim the call slot for an incoming `Hello` before accept/reject negotiation.
    async fn acquire_incoming_call_slot(
        &self,
        io: &mut SessionIo<'_>,
        peer: PublicKey,
        offer_id: u64,
        room: IncomingRoomDecision,
    ) -> Result<IncomingSlotDecision> {
        let directory = io.directory;
        let send = &mut *io.send;
        let connection = io.connection;
        let session_id = io.state.id;
        let call_slot = &self.call_slot;
        // The same comparison a crossed offer gets. An offer for another room, or for a
        // room when this side is in none with the peer, is refused, and an offer for this
        // side's room joins its handshake. A direct call tries to acquire the direct call
        // slot: the directory checks this session first, and the slot answers Busy for a
        // room as for any other call, so no room is looked up for it.
        let own = room.local.map(|local| CallKind::Room { hash: local.hash });
        let theirs = CallKind::of_offer(room.peer_room_hash);
        if let Some(refusal) = refusal_for(own, theirs) {
            send.enqueue(&refusal.answer(offer_id))?;
            Ok(match refusal {
                Refusal::NotInRoom => {
                    info!(event = "room_call_rejected_not_in_room");
                    IncomingSlotDecision::RejectedNotInRoom
                }
                Refusal::Busy => {
                    info!(event = "call_busy_sent_call_already_active");
                    IncomingSlotDecision::Busy
                }
            })
        } else if theirs != CallKind::Direct {
            Ok(IncomingSlotDecision::RoomMatch)
        } else {
            // The directory validates this session and acquires the slot in one turn, so
            // a replacement cannot become current between validation and taking over a
            // matching pending generation.
            let owner = match directory
                .reserve_incoming(peer, session_id, offer_id)
                .await?
            {
                IncomingReservation::Acquired { slot, accepted } => {
                    return Ok(IncomingSlotDecision::Acquired { slot, accepted });
                }
                IncomingReservation::Stale { absent } => {
                    // see IncomingSlotDecision::StaleSession
                    info!(event = "incoming_call_skipped_stale_session", peer.id = %peer);
                    if absent {
                        connection.close(VarInt::from_u32(0), &[]);
                    }
                    return Ok(IncomingSlotDecision::StaleSession);
                }
                IncomingReservation::Busy(owner) => owner,
            };
            // A direct call with this same peer can only hold the slot from a session this
            // one replaced, since this session is here negotiating. That call is ending
            // with its session, so wait for it rather than answering the caller's
            // re-driven offer with Busy.
            if owner.state == CallSlotState::ActiveDirect && owner.direct_peer == Some(peer) {
                info!(event = "incoming_call_waiting_for_superseded_call", peer.id = %peer);
                _ = timeout(
                    SUPERSEDED_CALL_RELEASE_TIMEOUT,
                    call_slot.wait_for_change(owner),
                )
                .await;
                match directory
                    .reserve_incoming(peer, session_id, offer_id)
                    .await?
                {
                    IncomingReservation::Acquired { slot, accepted } => {
                        return Ok(IncomingSlotDecision::Acquired { slot, accepted });
                    }
                    IncomingReservation::Stale { .. } => {
                        info!(event = "incoming_call_skipped_stale_session", peer.id = %peer);
                        return Ok(IncomingSlotDecision::StaleSession);
                    }
                    IncomingReservation::Busy(_) => {}
                }
            }
            info!(event = "call_busy_sent_call_already_active");
            send.enqueue(&ProtocolMessage::Busy { offer_id })?;
            Ok(IncomingSlotDecision::Busy)
        }
    }

    /// Negotiates an incoming call after `session_inner` has parsed and validated a peer `Hello`.
    ///
    /// Handles room vs direct routing, the accept prompt for direct calls, accept/reject/busy
    /// responses, and on success transitions into [`room_handshake`] or [`call_handshake`].
    ///
    /// Pre-condition: the peer `Hello` is already validated by the caller.
    /// Post-condition: on all returns except [`IncomingNegotiationOutcome::HandshakeComplete`],
    /// the global call slot is idle, in [`CallSlotState::RoomCall`], or keeps the call for
    /// a replacement session, as a parked prompt or in [`CallSlotState::AwaitingRedrive`].
    pub(in crate::internal::session) async fn negotiate_incoming_call(
        &self,
        io: &mut SessionIo<'_>,
        mut args: IncomingCallArgs<'_>,
    ) -> Result<IncomingNegotiationOutcome> {
        let peer = args.contact.peer_id;
        let call_slot = &self.call_slot;
        let mut pending_slot = None;
        let mut cancel_prompt = None;
        let mut accept_handle = None;
        let mut prompt_generation = None;
        let declined = ProtocolMessage::Reject {
            offer_id: args.offer_id,
            reason: RejectReason::Declined,
        };

        // Honor cancellation before acquiring any pending direct-call slot
        if io.state.stop_session.is_cancelled() {
            info!(event = "incoming_call_cancelled_before_acquire");
            return Ok(IncomingNegotiationOutcome::SessionStopped);
        }

        match self
            .acquire_incoming_call_slot(
                io,
                peer,
                args.offer_id,
                IncomingRoomDecision {
                    local: args.room,
                    peer_room_hash: args.peer_room_hash,
                },
            )
            .await?
        {
            IncomingSlotDecision::RoomMatch => {}
            IncomingSlotDecision::RejectedNotInRoom | IncomingSlotDecision::Busy => {
                return Ok(IncomingNegotiationOutcome::ContinueSession);
            }
            // `StaleSession` is terminal for the session task: this session is no longer the
            // directory's current entry for the peer (replaced by a collision winner or drained
            // with its iteration), so processing further messages on it is pointless and risks
            // acting on stale state. Unlike `Busy` — a transient state for a still-valid
            // session that may legitimately receive more traffic — a stale session exits
            // the session loop without writing a wire response. The dialer is informed via
            // connection teardown: if a fresh session exists for the peer it owns/closes
            // the relevant connection and serves the dialer on its own connection; if no
            // fresh session exists, `acquire_incoming_call_slot` already closed this
            // connection so the dialer sees a transport close instead of waiting the
            // full `HELLO_TIMEOUT` for a `HelloAck` that will never come.
            IncomingSlotDecision::StaleSession => {
                return Ok(IncomingNegotiationOutcome::SessionStopped);
            }
            IncomingSlotDecision::Acquired { slot, accepted } => {
                // An outbound collision winner may have displaced a prompt for this peer;
                // adopt it so the user's open prompt continues on this session. Validate
                // against the live slot snapshot: a matched generation carries no snapshot
                // on the slot guard even though the generation was preserved.
                let transferred = io.directory.prompts().take_valid(
                    peer,
                    args.offer_id,
                    self.call_slot.snapshot().ok(),
                );
                prompt_generation = slot.release_snapshot();
                pending_slot = Some(slot);
                if let Some(transfer) = transferred {
                    info!(event = "accept_prompt_transferred", peer.id = %peer);
                    let (handle, cancel) = transfer.into_prompt();
                    cancel_prompt = Some(cancel);
                    accept_handle = Some(handle);
                } else if accepted {
                    // The user already accepted this same offer on a session that a dial
                    // collision replaced; answer the caller's re-driven offer instead of
                    // prompting again.
                    info!(event = "accepted_answer_transferred", peer.id = %peer);
                } else if !io.directory.prompts().may_open(peer) {
                    // The user just turned this peer down, or did not answer it.
                    info!(event = "accept_prompt_paused_for_peer", peer.id = %peer);
                    io.directory
                        .release_pending(peer, io.state.id, &mut pending_slot)
                        .await?;
                    io.send.enqueue(&declined)?;
                    return Ok(IncomingNegotiationOutcome::ContinueSession);
                } else {
                    // Only direct calls show an accept prompt; room calls auto-accept.
                    let cancel = Arc::new(Notify::new());
                    accept_handle = Some(self.callbacks.get_accept_handle(
                        &args.contact.id,
                        args.other_ringtone.take(),
                        &cancel,
                    ));
                    cancel_prompt = Some(cancel);
                    if let Some(owner) = prompt_generation {
                        let offer = PromptOffer {
                            offer_id: args.offer_id,
                            deadline: args.offer_deadline,
                        };
                        io.directory
                            .prompts()
                            .expire_at_deadline(peer, offer, owner, call_slot);
                    }
                }
            }
        }

        let cancel_prompt_clone = cancel_prompt.clone();
        let mut prompt_guard = accept_handle.map(|handle| {
            AcceptPromptGuard::new(
                io.directory.prompts().clone(),
                self.call_slot.clone(),
                Arc::clone(io.state),
                peer,
                PromptOffer {
                    offer_id: args.offer_id,
                    deadline: args.offer_deadline,
                },
                prompt_generation,
                handle,
                cancel_prompt_clone.clone().expect("prompt cancel missing"),
            )
        });
        let accept_future = async {
            if let Some(guard) = prompt_guard.as_mut() {
                select! {
                    accept_result = guard.handle_mut() => accept_result,
                    _ = io.state.start_call_requested(call_slot, StartPermitUse::Accept) => {
                        // Local user pressed "accept" via start_call before the platform prompt resolved;
                        // cancel the prompt and proceed.
                        info!(event = "call_started_while_prompting");
                        if let Some(cancel) = cancel_prompt_clone {
                            cancel.notify_one();
                        }
                        Ok(true)
                    },
                }
            } else {
                Ok(true)
            }
        };

        let accept_result = select! {
                    biased;

                    // The frontend shows a call from the moment the user accepts it, so the
                    // answer counts even when the prompt ended for another reason at the same
                    // time. An offer without a prompt is answered at once, so nothing below
                    // applies to it, its prompt's deadline in particular.
                    accept_result = accept_future => accept_result,
                    _ = io.state.stop_session.cancelled() => {
                        info!(event = "session_stopped_during_accept_prompt");
                        // dropping `prompt_guard` parks the prompt for adoption when this session
                        // was displaced by an outbound collision winner, and cancels it otherwise.
                        // Park before telling the caller, whose offer is then re-driven on the
                        // replacement.
                        drop(prompt_guard);
                        abort_negotiation_session_stopped(
        io.directory,
                            peer,
                            io.state,
                            io.send,
                            &mut pending_slot,
                        )
                        .await?;
                        return Ok(IncomingNegotiationOutcome::SessionStopped);
                    }
                    _ = call_slot.hang_up_requested(peer) => {
                        // The local user hung up on the ringing offer: decline it so the caller
                        // hears back at once and the pending slot is free when `end_call` returns.
                        info!(event = "accept_prompt_declined_by_end_call", peer.id = %peer);
                        io.directory.prompts().declined(peer);
                        if let Some(guard) = prompt_guard.as_mut() {
                            guard.disarm();
                        }
                        io.directory.release_pending(peer,
                            io.state.id,
                            &mut pending_slot,
                        )
                        .await?;
                        // A hang-up ends this offer even when our own dial replaced the session
                        // meanwhile; the release only matches this negotiation's generation.
                        if let Some(slot) = pending_slot.take() {
                            slot.release()?;
                        }
                        if let Some(cancel) = cancel_prompt.as_ref() {
                            cancel.notify_one();
                        }
                        io.send.enqueue(&declined)?;
                        return Ok(IncomingNegotiationOutcome::ContinueSession);
                    }
                    _ = sleep_until(args.offer_deadline) => {
                        // The offer's one deadline, fixed when it first arrived: a prompt
                        // transferred to this session or re-driven on it keeps it. The
                        // callee decides expiry and tells the caller, whose own window
                        // is longer.
                        info!(event = "accept_prompt_offer_expired", peer.id = %peer, offer.id = args.offer_id);
                        match prompt_generation {
                            Some(owner) => io.directory.prompts().expire(peer, owner, call_slot),
                            None => io.directory.prompts().declined(peer),
                        }
                        if let Some(cancel) = cancel_prompt.as_ref() {
                            cancel.notify_one();
                        }
                        if let Some(guard) = prompt_guard.as_mut() {
                            guard.disarm();
                        }
                        io.directory.release_pending(peer,
                            io.state.id,
                            &mut pending_slot,
                        )
                        .await?;
                        _ = io.send.enqueue(&ProtocolMessage::Reject {
                            offer_id: args.offer_id,
                            reason: RejectReason::Unanswered,
                        });
                        return Ok(IncomingNegotiationOutcome::ContinueSession);
                    }
                    result = read_prompt_interruption(io.recv, args.offer_id) => {
                        // The caller's session was replaced by its own collision winner, which
                        // re-drives this call on the replacement. Keep the prompt and its pending
                        // generation parked for that session instead of treating it as a hang-up.
                        if matches!(
                            result,
                            Ok(ProtocolMessage::Goodbye {
                                reason: GoodbyeReason::SessionStopped | GoodbyeReason::SessionReplaced
                            })
                        ) && pending_slot.is_some()
                            && let Some(guard) = prompt_guard.as_mut()
                        {
                            info!(event = "accept_prompt_parked_for_caller_replacement", peer.id = %peer);
                            guard.park_for_replacement();
                            // Returning without `release_pending` leaves the pending generation to the
                            // parked prompt.
                            return Ok(IncomingNegotiationOutcome::ContinueSession);
                        }
                        // Receiving any message during the accept prompt means the caller hung up (Goodbye)
                        // or sent something out-of-protocol; abort negotiation but keep the session alive.
                        io.directory.release_pending(peer,
                            io.state.id,
                            &mut pending_slot,
                        )
                        .await?;
                        // The caller withdrew this offer (or, with a plain goodbye, hung up).
                        // When our own dial replaced this session meanwhile, `release_pending`
                        // keeps the generation for the replacement, but no re-drive is coming:
                        // drop the prompt instead of parking it, and release the generation (a
                        // newer call keeps its slot, as the release only matches this
                        // negotiation's snapshot).
                        let withdrawn = matches!(result, Ok(ProtocolMessage::Withdraw { .. }));
                        if withdrawn {
                            info!(event = "accept_prompt_offer_withdrawn", peer.id = %peer, offer.id = args.offer_id);
                            io.directory.withdraw_incoming(peer, args.offer_id);
                        }
                        if withdrawn
                            || matches!(
                                result,
                                Ok(ProtocolMessage::Goodbye {
                                    reason: GoodbyeReason::None
                                })
                            )
                        {
                            if let Some(guard) = prompt_guard.as_mut() {
                                guard.disarm();
                            }
                            if let Some(slot) = pending_slot.take() {
                                slot.release()?;
                            }
                        }
                        if let Some(cancel) = cancel_prompt {
                            cancel.notify_one();
                        }
                        let message = result?;
                        if !withdrawn && io.state.unexpected_messages.may_log() {
                            warn!(event = "accept_prompt_interrupted_by_message", ?message);
                        }
                        return Ok(IncomingNegotiationOutcome::ContinueSession);
                    }
                };
        if let Some(guard) = prompt_guard.as_mut() {
            guard.disarm();
        }
        let accepted = match accept_result {
            Ok(accepted) => accepted,
            Err(error) => {
                // The platform prompt task died without answering. Give up the
                // pending generation and decline before reporting the failure;
                // nothing else owns it once this negotiation returns.
                error!(event = "accept_prompt_task_failed", ?error);
                io.directory
                    .release_pending(peer, io.state.id, &mut pending_slot)
                    .await?;
                if let Some(cancel) = cancel_prompt.as_ref() {
                    cancel.notify_one();
                }
                _ = io.send.enqueue(&declined);
                return Err(error.into());
            }
        };
        if !accepted {
            if io.state.stop_session.is_cancelled() {
                abort_negotiation_session_stopped(
                    io.directory,
                    peer,
                    io.state,
                    io.send,
                    &mut pending_slot,
                )
                .await?;
                return Ok(IncomingNegotiationOutcome::SessionStopped);
            }
            io.directory.prompts().declined(peer);
            io.send.enqueue(&declined)?;
            io.directory
                .release_pending(peer, io.state.id, &mut pending_slot)
                .await?;
            return Ok(IncomingNegotiationOutcome::ContinueSession);
        }

        // The call the frontend shows from here on. Without a generation of its own the offer
        // crossed the user's own call, which outlives this negotiation.
        let accepted_call = prompt_generation.map(|owner| HeldCall {
            peer,
            offer_id: args.offer_id,
            owner,
            notice: session_stopped_notice(),
            events: self.events.clone(),
        });
        // Keep the user's answer to this offer: if a dial collision replaces this
        // session, the caller re-drives the same offer on the replacement, which
        // applies this answer.
        if prompt_guard.is_some()
            && !io
                .directory
                .accept_incoming(peer, io.state.id, args.offer_id, prompt_generation)
                .await?
        {
            info!(event = "accepted_call_already_over", peer.id = %peer);
            // Whatever closed the prompt has not told the frontend, which shows the call
            // since the user accepted it. The user's own call has reported its end.
            if prompt_generation.is_some_and(|owner| !call_slot.is_hung_up(owner)) {
                let (message, remote) = session_stopped_notice();
                self.events
                    .call_state(CallState::CallEnded(message, remote));
            }
            return Ok(IncomingNegotiationOutcome::SessionStopped);
        }

        // A browser asks for the microphone during setup and waits for as long as its user
        // takes, so the user can still hang up, and the offer can still expire. An offer
        // answered without a prompt here may be older than its deadline already.
        let setup_deadline = if prompt_guard.is_some() {
            args.offer_deadline
        } else {
            Instant::now() + HELLO_TIMEOUT
        };
        let setup = select! {
            biased;
            setup = self.early_state(io, peer, args.room, prompt_generation) => Ok(setup),
            _ = call_slot.hang_up_requested(peer), if accepted_call.is_some() => {
                Err(RejectReason::Declined)
            }
            _ = sleep_until(setup_deadline) => Err(RejectReason::Unanswered),
        };
        let setup = match setup {
            Ok(setup) => setup,
            Err(reason) => {
                info!(event = "accepted_call_ended_during_setup", peer.id = %peer, ?reason);
                self.end_failed_setup(io, &args, accepted_call, CALL_END_TIMEOUT.to_string())
                    .await?;
                io.send.enqueue(&ProtocolMessage::Reject {
                    offer_id: args.offer_id,
                    reason,
                })?;
                return Ok(IncomingNegotiationOutcome::ContinueSession);
            }
        };
        let mut call_state = match setup {
            Ok(Some(call_state)) => call_state,
            Ok(None) => {
                info!(event = "incoming_room_leg_without_room", peer.id = %peer);
                self.abandon_room_handshake(io.send);
                return Ok(IncomingNegotiationOutcome::HandshakeComplete);
            }
            Err(error) => {
                error!(event = "setup_call_failed", ?error);
                let message = CallEndMessage::from_error(&error);
                // Release local ownership before the best-effort peer notification.
                // A closed control stream must not leave the direct-call slot pending.
                self.end_failed_setup(io, &args, accepted_call, message.into_string())
                    .await?;
                _ = io.send.enqueue(&ProtocolMessage::Goodbye {
                    reason: GoodbyeReason::AudioDeviceError,
                });
                return Err(error);
            }
        };
        call_state.remote_configuration = args.remote_audio_header.clone();

        let outcome = self
            .answer_accepted_offer(io, &args, call_state, &mut pending_slot)
            .await;
        let session_lost = match &outcome {
            Ok(outcome) => matches!(outcome, IncomingNegotiationOutcome::SessionStopped),
            Err(error) => error.is_session_critical(),
        };
        // A call that connected has settled its slot itself.
        if !matches!(
            outcome,
            Ok(IncomingNegotiationOutcome::HandshakeComplete
                | IncomingNegotiationOutcome::SessionLost)
        ) && let Some(call) = accepted_call
        {
            let (message, remote) = call.notice.clone();
            if io
                .directory
                .settle_unconnected(io.state.id, call, session_lost)
                .await?
            {
                self.events
                    .call_state(CallState::CallEnded(message, remote));
            }
        }
        outcome
    }

    /// Ends a call whose setup did not finish, and tells the frontend if it still shows it.
    async fn end_failed_setup(
        &self,
        io: &SessionIo<'_>,
        args: &IncomingCallArgs<'_>,
        accepted_call: Option<HeldCall>,
        message: String,
    ) -> Result<()> {
        let ended = match accepted_call {
            Some(call) => {
                io.directory
                    .settle_unconnected(io.state.id, call, false)
                    .await?
            }
            // The room owns its call, and a direct call with this peer is another call.
            None if args.peer_room_hash.is_some() => false,
            // Nothing else places the user's own call once it answered this offer.
            None => {
                io.directory
                    .end_unanswered_if_current(args.contact.peer_id, io.state.id)
                    .await?
            }
        };
        if ended {
            self.events.call_state(CallState::CallEnded(message, false));
        }
        Ok(())
    }

    /// Answers an offer the user accepted, or a room offer, and runs its call. The caller
    /// settles a call that ends before it connects.
    async fn answer_accepted_offer(
        &self,
        io: &mut SessionIo<'_>,
        args: &IncomingCallArgs<'_>,
        call_state: EarlyCallState,
        pending_slot: &mut Option<PendingDirectCallSlot>,
    ) -> Result<IncomingNegotiationOutcome> {
        let peer = args.contact.peer_id;
        // The accept prompt can span a session collision; answering on a
        // replaced session strands the caller (its re-driven Hello lands on
        // the replacement, which no longer owns this negotiation). Leave
        // without a goodbye: the stale session's connection teardown already
        // informs the caller through its critical-error path, and an
        // explicit session-stopped goodbye is re-driven as "superseded"
        // forever while collisions keep replacing sessions.
        if !io.directory.is_current(peer, io.state.id).await {
            return Ok(IncomingNegotiationOutcome::SessionStopped);
        }
        // Our own dial is about to replace this session through the
        // collision tiebreaker. A HelloAck here would start the call on a
        // session that ends with it, so hold it until the dial lands (the
        // caller then re-drives the offer on the replacement, which applies
        // the recorded answer) or fails.
        if args.peer_room_hash.is_none() && self.winning_dial_in_flight(io.directory, peer).await {
            info!(event = "hello_ack_held_for_winning_dial", peer.id = %peer);
            select! {
                _ = self.wait_for_winning_dial(io.directory, peer) => {}
                _ = io.state.stop_session.cancelled() => {}
                // The call cannot become active any more, which declines the offer.
                _ = self.call_slot.hang_up_requested(peer) => {}
            }
            if io.state.stop_session.is_cancelled()
                || !io.directory.is_current(peer, io.state.id).await
            {
                _ = io.send.enqueue(&session_stopped_goodbye(io.state));
                return Ok(IncomingNegotiationOutcome::SessionStopped);
            }
        }
        match self
            .perform_call_handshake_dispatch(
                io,
                pending_slot,
                call_state,
                args.room,
                Some(args.offer_id),
            )
            .await?
        {
            HandshakeDispatch::Completed => {
                io.keep_alive.reset();
                Ok(IncomingNegotiationOutcome::HandshakeComplete)
            }
            HandshakeDispatch::SessionLost => {
                io.keep_alive.reset();
                Ok(IncomingNegotiationOutcome::SessionLost)
            }
            HandshakeDispatch::SessionStopped => Ok(IncomingNegotiationOutcome::SessionStopped),
        }
    }
}

/// Per-call inputs for [`Sessions::negotiate_incoming_call`].
pub(in crate::internal::session) struct IncomingCallArgs<'a> {
    pub(in crate::internal::session) contact: &'a Contact,
    pub(in crate::internal::session) remote_audio_header: AudioHeader,
    /// Room hash advertised by the peer in their `Hello`; `Some` means they intend a room call.
    pub(in crate::internal::session) peer_room_hash: Option<u64>,
    pub(in crate::internal::session) other_ringtone: Option<Vec<u8>>,
    pub(in crate::internal::session) room: Option<RoomIdentity>,
    /// The offer id from the peer's `Hello`.
    pub(in crate::internal::session) offer_id: u64,
    /// When the offer expires: fixed when this side first received it.
    pub(in crate::internal::session) offer_deadline: Instant,
}

/// Reads the message that interrupts an open accept prompt for `offer_id`. A
/// withdrawal of another offer and an answer the peer sent to one of this side's
/// own earlier offers belong to other offers and leave the prompt open.
async fn read_prompt_interruption(
    recv: &mut ControlReader,
    offer_id: u64,
) -> Result<ProtocolMessage> {
    loop {
        let message = recv.next().await?;
        match &message {
            ProtocolMessage::Withdraw {
                offer_id: withdrawn,
            } if *withdrawn != offer_id => {
                info!(
                    event = "stale_offer_withdrawal_ignored",
                    offer.id = withdrawn
                );
            }
            message if message.answered_offer().is_some() => {
                info!(
                    event = "stale_offer_answer_ignored",
                    offer.id = message.answered_offer()
                );
            }
            _ => return Ok(message),
        }
    }
}

/// Room-decision inputs to [`Sessions::acquire_incoming_call_slot`].
struct IncomingRoomDecision {
    local: Option<RoomIdentity>,
    pub(in crate::internal::session) peer_room_hash: Option<u64>,
}

/// Outcome of [`Sessions::negotiate_incoming_call`], mapped by [`Sessions::session_inner`].
pub(in crate::internal::session) enum IncomingNegotiationOutcome {
    /// Handshake finished.
    HandshakeComplete,
    /// The accepted call ran until its session went away; the session loop reads the
    /// transport's own ending.
    SessionLost,
    /// Negotiation ended without handshake.
    ContinueSession,
    /// Session was stopped during negotiation; exit session loop.
    SessionStopped,
}

impl IncomingNegotiationOutcome {
    pub(in crate::internal::session) fn to_step(&self) -> SessionStep {
        match self {
            Self::SessionStopped => SessionStep::Stop,
            _ => SessionStep::LegFinished,
        }
    }
}

/// How long a call offer waits for the active call with the same peer on a replaced
/// session to end before answering Busy.
const SUPERSEDED_CALL_RELEASE_TIMEOUT: Duration = Duration::from_secs(2);
