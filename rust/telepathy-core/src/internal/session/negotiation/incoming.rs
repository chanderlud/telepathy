//! Negotiates an offer the peer sent: the claim on the call slot, the wait for the user's
//! answer and the answer to the caller.

use super::{CallKind, HandshakeDispatch, refusal_for, session_stopped_goodbye};
use crate::internal::call::session_stopped_notice;
use crate::internal::call::slot::{
    CallId, CallSlotState, IncomingClaim, PendingAnswer, PromptOffer, PromptOutcome,
};
use crate::internal::directory::{IncomingReservation, OfferOver};
use crate::internal::error::{CALL_END_TIMEOUT, CallEndMessage};
use crate::internal::media::EarlyCallState;
use crate::internal::messages::{AudioHeader, GoodbyeReason, ProtocolMessage, RejectReason};
use crate::internal::room::RoomIdentity;
use crate::internal::session::Sessions;
use crate::internal::session::idle::{SessionIo, SessionStep};
use crate::internal::{HELLO_TIMEOUT, Result};
use crate::types::Contact;
use iroh::endpoint::VarInt;
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use tokio::select;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until, timeout};
use tracing::{error, info, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::{sleep_until, timeout};

/// How long a call offer waits for the active call with the same peer on a replaced
/// session to end before answering Busy.
const SUPERSEDED_CALL_RELEASE_TIMEOUT: Duration = Duration::from_secs(2);

impl<H> Sessions<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Claims what a validated `Hello` asks for, or answers it if that is not to be had.
    async fn claim_offer(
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

    /// Waits until the open prompt of `call` is settled and answers the caller unless the user
    /// accepted. Returns how the negotiation goes on in that case.
    async fn await_answer(
        &self,
        io: &mut SessionIo<'_>,
        args: &IncomingCallArgs<'_>,
        call: CallId,
        mut outcome: PendingAnswer,
    ) -> Result<Option<IncomingNegotiationOutcome>> {
        let peer = args.contact.peer_id;
        let offer_id = args.offer_id;
        let reject = |reason| ProtocolMessage::Reject { offer_id, reason };
        // The select runs again after every message, so that a caller that keeps writing
        // does not keep the user's answer or a stop from being seen.
        let settled = loop {
            select! {
                biased;
                settled = &mut outcome => break settled,
                _ = io.state.stop_session.cancelled() => {
                    info!(event = "session_stopped_during_accept_prompt");
                    // The prompt stays open for a replacement session. It has to be free for that
                    // before the caller hears of the replacement and sends its offer there.
                    outcome.leave(true);
                    _ = io.send.enqueue(&session_stopped_goodbye(io.state));
                    return Ok(Some(IncomingNegotiationOutcome::SessionStopped));
                }
                message = io.recv.next() => {
                    if let Ok(message) = &message && names_another_offer(message, offer_id) {
                        continue;
                    }
                    match &message {
                        // The caller's session was replaced by its own collision winner, on which
                        // it sends this offer again. The prompt waits for that.
                        Ok(ProtocolMessage::Goodbye {
                            reason: GoodbyeReason::SessionStopped | GoodbyeReason::SessionReplaced,
                        }) => {
                            info!(event = "accept_prompt_parked_for_caller_replacement", peer.id = %peer);
                        }
                        Ok(ProtocolMessage::Withdraw { .. }) => {
                            info!(event = "accept_prompt_offer_withdrawn", peer.id = %peer, offer.id = offer_id);
                            io.directory.withdraw_incoming(peer, offer_id);
                        }
                        // The caller hung up, also if this session has been replaced meanwhile.
                        Ok(ProtocolMessage::Goodbye { reason: GoodbyeReason::None }) => {
                            self.call_slot.caller_left(peer, offer_id);
                        }
                        // Anything else is out of protocol or a transport that failed.
                        _ => io.directory.end_ringing(peer, io.state.id, call).await,
                    }
                    let session_lost = match &message {
                        Ok(message) => matches!(message, ProtocolMessage::Goodbye { .. }),
                        Err(error) => error.is_session_critical(),
                    };
                    outcome.leave(session_lost);
                    // The caller still waits for its answer, unless it left or moved on.
                    let caller_moved_on = matches!(
                        &message,
                        Ok(ProtocolMessage::Withdraw { .. } | ProtocolMessage::Hello { .. })
                    );
                    if !session_lost && !caller_moved_on {
                        _ = io.send.enqueue(&reject(RejectReason::Declined));
                    }
                    let message = message?;
                    // The caller moved on to another offer without withdrawing this one. The
                    // session negotiates that offer next.
                    if matches!(message, ProtocolMessage::Hello { .. }) {
                        io.recv.put_back(message);
                        return Ok(Some(IncomingNegotiationOutcome::ContinueSession));
                    }
                    if !matches!(message, ProtocolMessage::Withdraw { .. })
                        && io.state.unexpected_messages.may_log()
                    {
                        warn!(event = "accept_prompt_interrupted_by_message", ?message);
                    }
                    return Ok(Some(IncomingNegotiationOutcome::ContinueSession));
                }
            }
        };
        match settled {
            Ok(PromptOutcome::Accepted) => return Ok(None),
            Ok(PromptOutcome::Declined) => {
                info!(event = "accept_prompt_declined", peer.id = %peer);
                io.send.enqueue(&reject(RejectReason::Declined))?;
            }
            // The callee decides expiry and tells the caller, whose own window is longer.
            Ok(PromptOutcome::Unanswered) => {
                info!(event = "accept_prompt_offer_expired", peer.id = %peer, offer.id = offer_id);
                _ = io.send.enqueue(&reject(RejectReason::Unanswered));
            }
            Ok(PromptOutcome::NotShown) => {
                warn!(event = "accept_prompt_not_shown", peer.id = %peer);
                _ = io.send.enqueue(&reject(RejectReason::Declined));
            }
            // The offer went on to another session, or the call is over and the caller knows
            // or will hear it from the end of this session.
            Err(_) => {}
        }
        Ok(Some(IncomingNegotiationOutcome::ContinueSession))
    }

    /// Negotiates an offer from a peer's validated `Hello`.
    pub(in crate::internal::session) async fn negotiate_incoming_call(
        &self,
        io: &mut SessionIo<'_>,
        mut args: IncomingCallArgs<'_>,
    ) -> Result<IncomingNegotiationOutcome> {
        let peer = args.contact.peer_id;

        if io.state.stop_session.is_cancelled() {
            info!(event = "incoming_call_cancelled_before_acquire");
            return Ok(IncomingNegotiationOutcome::SessionStopped);
        }

        // The prompt gets the ringtone, which can be large, so the call does not keep it.
        let ringtone = args.other_ringtone.take();
        let mut prompted = false;
        let mut crossed = false;
        let call = match self.claim_offer(io, &args, ringtone).await? {
            ClaimedOffer::Room => None,
            ClaimedOffer::Accepted(call) => Some(call),
            ClaimedOffer::Crossed(call) => {
                crossed = true;
                Some(call)
            }
            ClaimedOffer::Prompting(call, outcome) => {
                if let Some(refused) = self.await_answer(io, &args, call, outcome).await? {
                    return Ok(refused);
                }
                prompted = true;
                Some(call)
            }
            ClaimedOffer::Refused => return Ok(IncomingNegotiationOutcome::ContinueSession),
            ClaimedOffer::Over => return Ok(IncomingNegotiationOutcome::OfferOver),
            ClaimedOffer::StaleSession => return Ok(IncomingNegotiationOutcome::SessionStopped),
        };
        // A browser waits for the user to allow the microphone, so the user can still
        // hang up and the offer can still expire. An offer answered without a prompt here
        // may already be past its deadline.
        let setup_deadline = if prompted {
            args.offer_deadline
        } else {
            Instant::now() + HELLO_TIMEOUT
        };
        let setup = select! {
            biased;
            setup = self.early_state(io, peer, args.room, call) => Ok(setup),
            _ = self.call_over(call) => Err(RejectReason::Declined),
            _ = sleep_until(setup_deadline) => Err(RejectReason::Unanswered),
        };
        let setup = match setup {
            Ok(setup) => setup,
            Err(reason) => {
                info!(event = "accepted_call_ended_during_setup", peer.id = %peer, ?reason);
                if let Some(call) = call {
                    let notice = (CALL_END_TIMEOUT.to_string(), false);
                    io.directory
                        .settle(peer, io.state.id, call, false, notice)
                        .await;
                }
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
                let notice = (CallEndMessage::from_error(&error).into_string(), false);
                // Release local ownership before the best-effort peer notification.
                // A closed control stream must not leave the direct-call slot pending.
                if let Some(call) = call {
                    io.directory
                        .settle(peer, io.state.id, call, false, notice)
                        .await;
                }
                _ = io.send.enqueue(&ProtocolMessage::Goodbye {
                    reason: GoodbyeReason::AudioDeviceError,
                });
                return Err(error);
            }
        };
        // The peer can hang up on its crossing offer during the setup, on a connection that
        // waits behind this one. The user's call then goes on with an offer of its own.
        let offer = io.directory.incoming_offers().receive(peer, args.offer_id);
        if crossed && offer.is_withdrawn() {
            info!(
                event = "crossed_offer_already_withdrawn",
                offer.id = args.offer_id
            );
            return Ok(IncomingNegotiationOutcome::ContinueSession);
        }
        call_state.remote_configuration = args.remote_audio_header.clone();

        let outcome = self
            .answer_accepted_offer(io, &args, call_state, call)
            .await;
        let session_lost = match &outcome {
            Ok(outcome) => matches!(outcome, IncomingNegotiationOutcome::SessionStopped),
            Err(error) => error.is_session_critical(),
        };
        // A call that connected has settled its slot itself, and the user's own call goes on
        // when the peer withdrew the offer that crossed it.
        if !matches!(
            outcome,
            Ok(IncomingNegotiationOutcome::HandshakeComplete
                | IncomingNegotiationOutcome::SessionLost
                | IncomingNegotiationOutcome::OfferOver)
        ) && let Some(call) = call
        {
            let notice = session_stopped_notice();
            io.directory
                .settle(peer, io.state.id, call, session_lost, notice)
                .await;
        }
        outcome
    }

    /// Answers an offer the user accepted, or a room offer, and runs its call. The caller
    /// settles a call that ends before it connects.
    async fn answer_accepted_offer(
        &self,
        io: &mut SessionIo<'_>,
        args: &IncomingCallArgs<'_>,
        call_state: EarlyCallState,
        call: Option<CallId>,
    ) -> Result<IncomingNegotiationOutcome> {
        let peer = args.contact.peer_id;
        // An answer on a replaced session would strand the caller, whose re-driven Hello
        // lands on the replacement. Send no goodbye either. The closing connection
        // already tells the caller, and a session-stopped goodbye would be re-driven for
        // as long as collisions go on.
        if !io.directory.is_current(peer, io.state.id).await {
            return Ok(IncomingNegotiationOutcome::SessionStopped);
        }
        // Our own dial is about to replace this session, and a call answered here would
        // end with it. Hold the answer until the dial fails, or lands and the caller
        // re-drives the offer on the replacement.
        if let Some(call) = call
            && self.winning_dial_in_flight(io.directory, peer).await
        {
            info!(event = "hello_ack_held_for_winning_dial", peer.id = %peer);
            select! {
                _ = self.wait_for_winning_dial(io.directory, peer) => {}
                _ = io.state.stop_session.cancelled() => {}
                // The call cannot become active any more, which declines the offer.
                _ = self.call_slot.wait_until_over(call) => {}
            }
            if io.state.stop_session.is_cancelled()
                || !io.directory.is_current(peer, io.state.id).await
            {
                _ = io.send.enqueue(&session_stopped_goodbye(io.state));
                return Ok(IncomingNegotiationOutcome::SessionStopped);
            }
        }
        match self
            .perform_call_handshake_dispatch(io, call, call_state, args.room, Some(args.offer_id))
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
            HandshakeDispatch::OfferWithdrawn => Ok(IncomingNegotiationOutcome::OfferOver),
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
    pub(in crate::internal::session) offer_id: u64,
    /// When the offer expires: fixed when this side first received it.
    pub(in crate::internal::session) offer_deadline: Instant,
}

/// What a peer's `Hello` got.
enum ClaimedOffer {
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

/// Outcome of [`Sessions::negotiate_incoming_call`], mapped by [`Sessions::session_inner`].
pub(in crate::internal::session) enum IncomingNegotiationOutcome {
    HandshakeComplete,
    /// The accepted call ran until its session went away; the session loop reads the
    /// transport's own ending.
    SessionLost,
    /// Negotiation ended without handshake.
    ContinueSession,
    /// The offer was discarded before any negotiation, or withdrawn before its answer.
    OfferOver,
    /// Session was stopped during negotiation; exit session loop.
    SessionStopped,
}

impl IncomingNegotiationOutcome {
    pub(in crate::internal::session) fn to_step(&self) -> SessionStep {
        match self {
            Self::SessionStopped => SessionStep::Stop,
            Self::OfferOver => SessionStep::Continue,
            _ => SessionStep::LegFinished,
        }
    }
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

/// Whether `message` is a withdrawal or an answer that names another offer than the one
/// that rings, which leaves the prompt open.
fn names_another_offer(message: &ProtocolMessage, offer_id: u64) -> bool {
    match message {
        ProtocolMessage::Withdraw {
            offer_id: withdrawn,
        } if *withdrawn != offer_id => {
            info!(
                event = "stale_offer_withdrawal_ignored",
                offer.id = withdrawn
            );
            true
        }
        message if message.answered_offer().is_some() => {
            info!(
                event = "stale_offer_answer_ignored",
                offer.id = message.answered_offer()
            );
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An offer that was over before its negotiation is routine traffic, so it does not
    /// end the one leg of a room member's session.
    #[test]
    fn an_offer_that_was_over_counts_as_no_leg_and_only_a_stop_ends_the_session() {
        use IncomingNegotiationOutcome::{
            ContinueSession, HandshakeComplete, OfferOver, SessionLost, SessionStopped,
        };
        assert_eq!(SessionStopped.to_step(), SessionStep::Stop);
        assert_eq!(OfferOver.to_step(), SessionStep::Continue);
        for negotiated in [HandshakeComplete, SessionLost, ContinueSession] {
            assert_eq!(negotiated.to_step(), SessionStep::LegFinished);
        }
    }
}
