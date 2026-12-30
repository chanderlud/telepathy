use super::{DirectoryHandle, DirectoryState};
use crate::engine::call::slot::{CallId, StartedCall};
use crate::engine::media::devices::StagedCallInput;
use iroh::PublicKey;
use tokio::sync::{oneshot, watch};
use tokio_util::sync::CancellationToken;
use tracing::debug;

/// Outcome of a public start's directory turn.
pub(crate) enum CallStart {
    /// The operation was cancelled before the turn ran. Nothing changed.
    Cancelled,
    /// No session, and nothing in flight can publish one.
    NoSession,
    /// No session can take the call yet, but one may be published soon. The receiver
    /// was subscribed in the same turn as this decision.
    Wait(watch::Receiver<u64>),
    Busy,
    /// A session already owns an outgoing call to this peer.
    InProgress(CallId),
    /// The start placed the call, which the current session was told to offer, or
    /// accepted the peer's offer. The user ends the call with `end_call`.
    Started(CallId),
}

impl DirectoryHandle {
    /// Starts a public call in one turn (see [`DirectoryState::start_call`]). A
    /// cancellation before the turn changes nothing. After it the session owns the call,
    /// so a requester that is dropped leaves nothing to undo.
    pub(crate) async fn start_call(
        &self,
        peer: PublicKey,
        operation: CancellationToken,
        input: StagedCallInput,
    ) -> CallStart {
        let (reply, response) = oneshot::channel();
        let sent = self
            .turns
            .send(Box::new(move |state| {
                if reply.is_closed() {
                    debug!(event = "start_call_abandoned_before_turn", peer.id = %peer);
                    return;
                }
                _ = reply.send(state.start_call(peer, operation.is_cancelled(), &input));
            }))
            .await;
        if sent.is_err() {
            return CallStart::NoSession;
        }
        response.await.unwrap_or(CallStart::NoSession)
    }
}

impl DirectoryState {
    /// Starts a public call in one turn, so that nothing displaces it between taking the
    /// slot and notifying the session.
    pub(crate) fn start_call(
        &mut self,
        peer: PublicKey,
        cancelled: bool,
        input: &StagedCallInput,
    ) -> CallStart {
        if cancelled {
            return CallStart::Cancelled;
        }
        if !self.is_accepting() {
            return CallStart::NoSession;
        }
        let Some(session) = self.sessions.get(&peer) else {
            return if self.availability.is_waiting(peer) {
                CallStart::Wait(self.changes.subscribe())
            } else {
                CallStart::NoSession
            };
        };
        // The session only delivers its last messages now. A candidate behind it takes
        // over, or it retires, and either wakes the start.
        if session.is_finished() {
            return CallStart::Wait(self.changes.subscribe());
        }
        match self.call_slot.start(peer) {
            StartedCall::Placed(call) => {
                self.incoming_offers.accepted(peer);
                input.install(&self.call_slot, call);
                session.request_start_call(call);
                CallStart::Started(call)
            }
            StartedCall::Answered(call) => {
                input.install(&self.call_slot, call);
                CallStart::Started(call)
            }
            StartedCall::InProgress(call) => CallStart::InProgress(call),
            StartedCall::Busy => CallStart::Busy,
        }
    }
}
