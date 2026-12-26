//! Call negotiation on an idle session: incoming offers, outgoing offers and
//! the dispatch of a negotiated call into a direct call or a room handshake.

mod crossing;
mod incoming;
mod outgoing;

pub(super) use crossing::{CallKind, Refusal, VoidOffers, refusal_for};
use crossing::{Offering, OfferingStep};
pub(super) use incoming::IncomingCallArgs;
pub(super) use outgoing::OutgoingCallArgs;

use super::idle::SessionIo;
use crate::internal::Result;
use crate::internal::call::CallClose;
use crate::internal::call::slot::{CallSlotSnapshot, PendingDirectCallSlot};
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::directory::collision::should_keep_new_session;
use crate::internal::directory::{DirectoryHandle, Replacement};
use crate::internal::media::EarlyCallState;
use crate::internal::messages::{GoodbyeReason, ProtocolMessage};
use crate::internal::room::RoomIdentity;
use crate::internal::session::Sessions;
use crate::internal::session::{ControlWriter, SessionState};
use iroh::PublicKey;
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use tokio::select;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until, timeout};
use tracing::{debug, info};
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::{sleep_until, timeout};

impl<C, H> Sessions<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// The early state an offer or an answer announces. A room leg announces the
    /// plan its room captures with. Returns `None` when that room has ended.
    async fn early_state(
        &self,
        io: &SessionIo<'_>,
        peer: PublicKey,
        room: Option<RoomIdentity>,
        owner: Option<CallSlotSnapshot>,
    ) -> Result<Option<EarlyCallState>> {
        let Some(room) = room else {
            return self.calls.setup(peer, owner).await.map(Some);
        };
        let capture = self
            .rooms
            .await_capture_plan(&io.state.stop_session, &peer, room)
            .await?;
        Ok(capture.map(|capture| EarlyCallState::new(peer, capture)))
    }

    /// Routes a negotiated call into [`room_handshake`] or [`call_handshake`] depending on call kind.
    ///
    /// `accepted_offer` is the peer's offer this side accepted, when this side is the
    /// callee. It is answered here: a direct call only once it is active, so that a call
    /// the user hung up on is never answered.
    ///
    /// On [`HandshakeDispatch::Completed`] the caller must call [`finalize_handshake_success`].
    ///
    /// Both handshakes are boxed. A session's future otherwise embeds the whole
    /// call (controller, media, video), which takes the type past rustc's
    /// default query depth in every crate that instantiates the session with
    /// its own callbacks and audio host.
    pub(super) async fn perform_call_handshake_dispatch(
        &self,
        io: &mut SessionIo<'_>,
        pending_slot: &mut Option<PendingDirectCallSlot>,
        call_state: EarlyCallState,
        expected_room: Option<RoomIdentity>,
        accepted_offer: Option<u64>,
    ) -> Result<HandshakeDispatch> {
        if let Some(expected_room) = expected_room {
            if let Some(offer_id) = accepted_offer {
                let answer = call_state.hello_ack(offer_id);
                io.send.enqueue(&answer)?;
            }
            Box::pin(self.room_handshake(
                io.send,
                io.recv,
                io.connection,
                call_state,
                io.state,
                expected_room,
            ))
            .await?;
            Ok(HandshakeDispatch::Completed)
        } else if let Some(_slot) = pending_slot.take() {
            match Box::pin(self.calls.call_handshake(io, call_state, accepted_offer)).await {
                Ok(CallClose::Ended) => Ok(HandshakeDispatch::Completed),
                Ok(CallClose::SessionLost) => Ok(HandshakeDispatch::SessionLost),
                Err(error) if error.is_session_stopped() => Ok(HandshakeDispatch::SessionStopped),
                Err(error) => Err(error),
            }
        } else {
            Ok(HandshakeDispatch::Completed)
        }
    }

    /// Whether our own dial to `peer` is still connecting and will replace the current
    /// session through the collision tiebreaker once it lands.
    pub(in crate::internal::session) async fn winning_dial_in_flight(
        &self,
        directory: &DirectoryHandle,
        peer: PublicKey,
    ) -> bool {
        directory.dials().in_flight(peer)
            && should_keep_new_session(&self.runtime.peer_id().await, &peer, true)
    }

    /// Waits, bounded, for our in-flight dials to `peer` to land or fail.
    pub(in crate::internal::session) async fn wait_for_winning_dial(
        &self,
        directory: &DirectoryHandle,
        peer: PublicKey,
    ) {
        _ = timeout(WINNING_DIAL_WAIT, directory.dials().wait_landed(peer)).await;
    }

    /// Applies the peer's withdrawal of its own offer `offer_id`. It names an offer whose
    /// prompt is parked for a replacement session, one this side holds a call for, or one
    /// not yet seen here (its Hello may still be in flight on another connection). A call
    /// this side offered is not that offer and is left alone.
    pub(in crate::internal::session) fn peer_withdrew_offer(
        &self,
        directory: &DirectoryHandle,
        peer: PublicKey,
        offer_id: u64,
    ) {
        directory.withdraw_incoming(peer, offer_id);
        if directory
            .prompts()
            .withdraw(peer, offer_id, &self.call_slot)
        {
            info!(event = "parked_accept_transfer_withdrawn", peer.id = %peer, offer.id = offer_id);
        } else {
            debug!(event = "offer_withdrawn_without_prompt", peer.id = %peer, offer.id = offer_id);
        }
    }

    /// Waits until `deadline` for a collision replacement for `peer` to materialize
    /// while the pending outgoing call `owner` could still be re-driven. An installed
    /// replacement (`Replaced`) and a deferred candidate (`CandidateRegistered`) both
    /// stop the wait at once, as does the end of that call.
    ///
    /// Each look is one directory turn that also subscribes to the next change, so
    /// nothing that arrives between two looks is missed. With `claim_terminal` the
    /// candidate reported here has taken on the call's end in that same turn.
    pub(in crate::internal::session) async fn wait_for_pending_outgoing_replacement(
        &self,
        directory: &DirectoryHandle,
        peer: PublicKey,
        session_id: Uuid,
        owner: CallSlotSnapshot,
        deadline: Instant,
        claim_terminal: bool,
    ) -> PendingOutgoingWait {
        loop {
            let mut changes = match directory
                .replacement_for(peer, session_id, claim_terminal)
                .await
            {
                Some(Replacement::Replaced) => return PendingOutgoingWait::Replaced,
                Some(Replacement::Candidate) => {
                    return PendingOutgoingWait::CandidateRegistered;
                }
                Some(Replacement::Wait(changes)) => changes,
                None => return PendingOutgoingWait::Elapsed,
            };
            select! {
                changed = changes.changed() => {
                    if changed.is_err() {
                        return PendingOutgoingWait::Elapsed;
                    }
                }
                _ = self.call_slot.wait_for_change(owner) => return PendingOutgoingWait::Elapsed,
                _ = sleep_until(deadline) => return PendingOutgoingWait::Elapsed,
            }
        }
    }
}

/// Result of routing a negotiated call into room or direct handshake.
pub(super) enum HandshakeDispatch {
    Completed,
    /// The call ran and ended because its session went away.
    SessionLost,
    SessionStopped,
}

pub(in crate::internal::session) const PENDING_OUTGOING_REPLACEMENT_GRACE: Duration =
    Duration::from_millis(500);

/// How long a HelloAck is held for our own collision-winning dial to land or fail.
const WINNING_DIAL_WAIT: Duration = Duration::from_secs(5);

/// Outcome of waiting for a pending outgoing call's replacement to materialize.
pub(in crate::internal::session) enum PendingOutgoingWait {
    /// a replacement session installed for the peer
    Replaced,
    /// a deferred collision candidate registered for this session; its resolution owns
    /// the pending call (re-drive on promote, terminalize on abort)
    CandidateRegistered,
    /// neither happened within the grace window
    Elapsed,
}

/// The goodbye a session sends its peer when stopped mid-negotiation. A session replaced
/// by our own collision-winning dial says so: the peer's offer continues on the
/// replacement, which is already established on this side.
fn session_stopped_goodbye(state: &SessionState) -> ProtocolMessage {
    let reason = if state.was_replaced_by_outbound() {
        GoodbyeReason::SessionReplaced
    } else {
        GoodbyeReason::SessionStopped
    };
    ProtocolMessage::Goodbye { reason }
}

/// Sends a session-stopped `Goodbye` and releases this negotiation's pending generation.
pub(super) async fn abort_negotiation_session_stopped(
    directory: &DirectoryHandle,
    peer: PublicKey,
    state: &SessionState,
    send: &mut ControlWriter,
    pending_slot: &mut Option<PendingDirectCallSlot>,
) -> Result<()> {
    _ = send.enqueue(&session_stopped_goodbye(state));
    directory
        .release_pending(peer, state.id, pending_slot, None)
        .await;
    Ok(())
}
