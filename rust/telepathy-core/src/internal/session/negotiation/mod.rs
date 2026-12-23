//! Call negotiation on an idle session: incoming offers, outgoing offers and
//! the dispatch of a negotiated call into a direct call or a room handshake.

mod incoming;
mod outgoing;

pub(super) use incoming::IncomingCallArgs;
pub(super) use outgoing::OutgoingCallArgs;

use super::idle::SessionIo;
use crate::internal::Result;
use crate::internal::call::CallClose;
use crate::internal::call::slot::{CallSlotState, PendingDirectCallSlot};
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::directory::collision::should_keep_new_session;
use crate::internal::directory::{DirectoryHandle, ReplacementProgress};
use crate::internal::media::EarlyCallState;
use crate::internal::messages::{GoodbyeReason, ProtocolMessage};
use crate::internal::room::RoomIdentity;
use crate::internal::session::Sessions;
use crate::internal::session::{SessionState, write_message};
use iroh::PublicKey;
use iroh::endpoint::SendStream;
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, interval, timeout};
use tokio_util::codec::{FramedWrite, LengthDelimitedCodec};
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::{interval, timeout};

impl<C, H> Sessions<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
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
                write_message(io.send, &answer).await?;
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

    /// Briefly waits for a collision replacement for `peer` to materialize while a
    /// pending outgoing call could still be re-driven. An installed replacement
    /// (`Replaced`) and a freshly registered deferred candidate
    /// (`CandidateRegistered`) both stop the wait promptly.
    pub(in crate::internal::session) async fn wait_for_pending_outgoing_replacement(
        &self,
        directory: &DirectoryHandle,
        peer: PublicKey,
        session_id: Uuid,
        deadline: Instant,
    ) -> PendingOutgoingWait {
        let mut poll = interval(PENDING_OUTGOING_REPLACEMENT_POLL);
        loop {
            poll.tick().await;
            match directory.replacement_progress(peer, session_id).await {
                ReplacementProgress::Replaced => return PendingOutgoingWait::Replaced,
                ReplacementProgress::CandidateRegistered => {
                    return PendingOutgoingWait::CandidateRegistered;
                }
                ReplacementProgress::None => {}
            }
            if !matches!(self.call_slot.current(), CallSlotState::PendingOutgoing)
                || Instant::now() >= deadline
            {
                return PendingOutgoingWait::Elapsed;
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
const PENDING_OUTGOING_REPLACEMENT_POLL: Duration = Duration::from_millis(10);

/// How long a session replaced by our own dial waits for the peer to acknowledge its
/// replacement goodbye. Dropping the connection discards data the peer has not read.
const REPLACEMENT_GOODBYE_DELIVERY_TIMEOUT: Duration = Duration::from_secs(1);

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

/// Sends the goodbye for a session stopped mid-negotiation. A session replaced by our own
/// dial drops its connection right after, and closing a connection discards stream data
/// the peer has not read, so the replacement goodbye finishes the stream and waits
/// (bounded) for the peer to acknowledge it.
pub(super) async fn send_session_stopped_goodbye(
    send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
    state: &SessionState,
) {
    if write_message(send, &session_stopped_goodbye(state))
        .await
        .is_err()
        || !state.was_replaced_by_outbound()
    {
        return;
    }
    if send.get_mut().finish().is_ok() {
        _ = timeout(
            REPLACEMENT_GOODBYE_DELIVERY_TIMEOUT,
            send.get_ref().stopped(),
        )
        .await;
    }
}

/// Sends a session-stopped `Goodbye` and releases this negotiation's pending generation.
pub(super) async fn abort_negotiation_session_stopped(
    directory: &DirectoryHandle,
    peer: PublicKey,
    state: &SessionState,
    send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
    pending_slot: &mut Option<PendingDirectCallSlot>,
) -> Result<()> {
    send_session_stopped_goodbye(send, state).await;
    directory
        .release_pending(peer, state.id, pending_slot)
        .await?;
    Ok(())
}
