//! Negotiates an offer this side sends: slot reservation, the Hello and its
//! deadline, simultaneous dials and the peer's answer.

mod offer;
mod response;

use crate::engine::Result;
use crate::engine::call::session_stopped_notice;
use crate::engine::call::slot::{CallId, CallSlotState};
use crate::engine::error::CallEndMessage;
use crate::engine::room::RoomIdentity;
use crate::engine::session::Sessions;
use crate::engine::session::idle::{SessionIo, SessionStep};
use crate::types::Contact;
use telepathy_audio::devices::AudioHost;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
use tracing::{info, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

impl<H> Sessions<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(in crate::engine::session) async fn negotiate_outgoing_call(
        &self,
        io: &mut SessionIo<'_>,
        args: OutgoingCallArgs<'_>,
    ) -> Result<OutgoingNegotiationOutcome> {
        let peer = args.contact.peer_id;
        let call_slot = &self.call_slot;

        if io.state.stop_session.is_cancelled() {
            info!(event = "outgoing_call_cancelled_before_acquire");
            return Ok(OutgoingNegotiationOutcome::SessionStopped);
        }
        let call = match args.leg {
            OutgoingLeg::Room(_) if call_slot.current() == CallSlotState::RoomCall => None,
            OutgoingLeg::Room(_) => {
                warn!(event = "outgoing_room_call_without_room_slot");
                return Ok(OutgoingNegotiationOutcome::CallEnded);
            }
            OutgoingLeg::Direct(id) => {
                // The call this start was for is over, which its end has reported, or the
                // replacement of this session re-drives it.
                if !io.directory.may_place(peer, io.state.id, id).await {
                    info!(event = "outgoing_call_skipped_without_slot", peer.id = %peer);
                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                }
                Some(id)
            }
        };

        let response = match self.offer_call(io, &args, call).await {
            // The candidate places the call, or its end reports the call's.
            Ok(HelloResponse::LeftToCandidate) => {
                return Ok(OutgoingNegotiationOutcome::SessionStopped);
            }
            // The session-error path ends the call, unless a collision replacement has
            // installed and re-drives it.
            Err(error) if error.is_session_critical() => return Err(error),
            // The call has run and ended by itself.
            Ok(HelloResponse::Completed) => {
                return Ok(OutgoingNegotiationOutcome::HandshakeComplete);
            }
            response => response,
        };
        let notice = match &response {
            Err(error) => (CallEndMessage::from_error(error).into_string(), false),
            Ok(HelloResponse::EndedWith(message)) => (message.clone(), true),
            Ok(_) => session_stopped_notice(),
        };
        // A room leg holds no slot and ends without a report.
        if let Some(call) = call {
            io.directory
                .settle(peer, io.state.id, call, false, notice)
                .await;
        }
        Ok(match response? {
            HelloResponse::SessionStopped => OutgoingNegotiationOutcome::SessionStopped,
            _ => OutgoingNegotiationOutcome::CallEnded,
        })
    }

    /// Resolves once `call` is over, because the user hung up. A room leg has no call.
    pub(super) async fn call_over(&self, call: Option<CallId>) {
        match call {
            Some(call) => self.call_slot.wait_until_over(call).await,
            None => std::future::pending().await,
        }
    }
}

/// Per-call inputs for [`Sessions::negotiate_outgoing_call`].
pub(in crate::engine::session) struct OutgoingCallArgs<'a> {
    pub(in crate::engine::session) contact: &'a Contact,
    pub(in crate::engine::session) leg: OutgoingLeg,
}

/// What an outgoing offer is for.
#[derive(Clone, Copy)]
pub(in crate::engine::session) enum OutgoingLeg {
    /// The user's own call.
    Direct(CallId),
    /// A member's leg of the room the user is in.
    Room(RoomIdentity),
}

impl OutgoingLeg {
    fn room(self) -> Option<RoomIdentity> {
        match self {
            Self::Direct(_) => None,
            Self::Room(room) => Some(room),
        }
    }
}

/// The offer an outgoing negotiation is waiting on.
#[derive(Clone, Copy)]
struct LiveOffer {
    offer_id: u64,
    /// The caller's deadline. An offer still being written gets a full window from now.
    deadline: Instant,
}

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
pub(in crate::engine::session) enum OutgoingNegotiationOutcome {
    /// Handshake finished.
    HandshakeComplete,
    /// Call ended before handshake.
    CallEnded,
    /// Session was stopped during negotiation; exit session loop.
    SessionStopped,
}

impl OutgoingNegotiationOutcome {
    pub(in crate::engine::session) fn to_step(&self) -> SessionStep {
        match self {
            Self::SessionStopped => SessionStep::Stop,
            _ => SessionStep::LegFinished,
        }
    }
}

#[cfg(test)]
mod tests;
