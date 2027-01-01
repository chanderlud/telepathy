//! Negotiates an offer the peer sent: the claim on the call slot, the wait for the user's
//! answer and the answer to the caller.

mod claim;
mod ringing;

use crate::engine::call::session_stopped_notice;
use crate::engine::call::slot::CallId;
use crate::engine::error::{CALL_END_TIMEOUT, CallEndMessage};
use crate::engine::media::EarlyCallState;
use crate::engine::room::RoomIdentity;
use crate::engine::session::Sessions;
use crate::engine::session::idle::{SessionIo, SessionStep};
use crate::engine::session::messages::{AudioHeader, GoodbyeReason, ProtocolMessage, RejectReason};
use crate::engine::session::negotiation::{HandshakeDispatch, session_stopped_goodbye};
use crate::engine::{HELLO_TIMEOUT, Result};
use crate::types::Contact;
use claim::ClaimedOffer;
use telepathy_audio::devices::AudioHost;
use tokio::select;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until};
use tracing::{error, info};
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::sleep_until;

impl<H> Sessions<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Negotiates an offer from a peer's validated `Hello`.
    pub(in crate::engine::session) async fn negotiate_incoming_call(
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
            if io
                .leaves_call_to_another_session(&self.call_slot, peer, call)
                .await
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
pub(in crate::engine::session) struct IncomingCallArgs<'a> {
    pub(in crate::engine::session) contact: &'a Contact,
    pub(in crate::engine::session) remote_audio_header: AudioHeader,
    /// Room hash advertised by the peer in their `Hello`; `Some` means they intend a room call.
    pub(in crate::engine::session) peer_room_hash: Option<u64>,
    pub(in crate::engine::session) other_ringtone: Option<Vec<u8>>,
    pub(in crate::engine::session) room: Option<RoomIdentity>,
    pub(in crate::engine::session) offer_id: u64,
    /// When the offer expires: fixed when this side first received it.
    pub(in crate::engine::session) offer_deadline: Instant,
}

/// Outcome of [`Sessions::negotiate_incoming_call`], mapped by [`Sessions::session_inner`].
pub(in crate::engine::session) enum IncomingNegotiationOutcome {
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
    pub(in crate::engine::session) fn to_step(&self) -> SessionStep {
        match self {
            Self::SessionStopped => SessionStep::Stop,
            Self::OfferOver => SessionStep::Continue,
            _ => SessionStep::LegFinished,
        }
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
