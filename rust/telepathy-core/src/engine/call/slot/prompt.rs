//! The prompt that asks the user about a peer's offer, and its answer.

use super::current::{Acceptance, Call, CallKind, Current, DirectCall, Phase};
use super::{CallId, CallSlot};
use crate::engine::call::session_stopped_notice;
use crate::engine::directory::IncomingOffers;
use std::pin::Pin;
use std::sync::MutexGuard;
use std::task::{Context, Poll};
use tokio::sync::oneshot;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::{CancellationToken, DropGuard};
use tracing::info;
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::sleep_until;

/// The offer an accept prompt answers and when it expires.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PromptOffer {
    pub(crate) offer_id: u64,
    /// The offer's deadline, fixed when the callee first received it.
    pub(crate) deadline: Instant,
}

/// How an offer the user was asked about was settled. The negotiation that waits for it
/// answers the caller.
#[derive(Debug)]
pub(crate) enum PromptOutcome {
    Accepted,
    Declined,
    /// The offer reached its deadline.
    Unanswered,
    /// The frontend could not show the prompt.
    NotShown,
}

/// Waits for the answer to an open prompt. The user may accept at the very moment the
/// negotiation stops waiting, so dropping this unread gives the call up as one that lost
/// its session.
pub(crate) struct PendingAnswer {
    pub(super) slot: CallSlot,
    pub(super) call: CallId,
    pub(super) session: Uuid,
    pub(super) outcome: oneshot::Receiver<PromptOutcome>,
}

impl PendingAnswer {
    /// Stops waiting because the negotiation is over, with or without its session.
    pub(crate) fn leave(mut self, session_lost: bool) {
        self.give_up(session_lost);
    }

    fn give_up(&mut self, session_lost: bool) {
        self.outcome.close();
        if let Ok(PromptOutcome::Accepted) = self.outcome.try_recv() {
            let notice = session_stopped_notice();
            self.slot
                .settle(self.call, self.session, session_lost, notice);
        }
    }
}

impl Future for PendingAnswer {
    type Output = std::result::Result<PromptOutcome, oneshot::error::RecvError>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.outcome).poll(context)
    }
}

impl Drop for PendingAnswer {
    fn drop(&mut self) {
        self.give_up(true);
    }
}

/// An offer the user has not answered yet. It stays open while the caller moves the offer
/// to another session.
pub(super) struct Prompt {
    pub(super) offer: PromptOffer,
    /// The session whose negotiation waits for the outcome. Once the receiver is closed that
    /// negotiation is gone, and the prompt waits for the offer on another session.
    pub(super) listener: (Uuid, oneshot::Sender<PromptOutcome>),
    /// Stops the task that watches the prompt.
    pub(super) _watch: DropGuard,
    pub(super) offers: IncomingOffers,
}

impl CallSlot {
    /// Ends the call `id` at the offer's `deadline` if it still rings then, or at once when
    /// the frontend could not show the prompt.
    pub(super) async fn watch_prompt(
        self,
        id: CallId,
        deadline: Instant,
        not_shown: oneshot::Receiver<()>,
        settled: CancellationToken,
    ) {
        let not_shown = async {
            if not_shown.await.is_err() {
                std::future::pending().await
            }
        };
        let refused = tokio::select! {
            _ = settled.cancelled() => return,
            _ = sleep_until(deadline) => PromptOutcome::Unanswered,
            _ = not_shown => PromptOutcome::NotShown,
        };
        let mut current = self.lock();
        if current.rings(id) {
            self.events.incoming_call_closed(id);
            self.refuse_prompt(id, current, refused);
        }
    }

    /// The user's answer to the prompt of the call `id`. Returns `false` when that call does
    /// not ring any more, so there is no call to show.
    pub(crate) fn answer(&self, id: CallId, accept: bool) -> bool {
        let mut current = self.lock();
        let rings = current.rings(id);
        if rings && accept {
            self.accept_prompt(id, current);
        } else if rings {
            self.refuse_prompt(id, current, PromptOutcome::Declined);
        }
        rings
    }

    /// Accepts the offer the call `id` rings for. When no negotiation waits for the
    /// answer, the caller is moving its offer to another session and the call is held for
    /// it.
    pub(super) fn accept_prompt(&self, id: CallId, mut current: MutexGuard<'_, Current>) {
        let Some((peer, prompt)) = current.take_ringing(id) else {
            return;
        };
        // The outcome goes out while the slot is locked. Whether the negotiation got it decides
        // who has the call.
        let (session, listener) = prompt.listener;
        let session = listener
            .send(PromptOutcome::Accepted)
            .ok()
            .map(|()| session);
        let acceptance = Acceptance::new(peer, prompt.offer.offer_id, session, &prompt.offers);
        let phase = match session {
            Some(_) => Phase::Accepted(acceptance),
            None => {
                let until = acceptance.until.unwrap_or_else(Instant::now);
                self.held(id, acceptance, until, session_stopped_notice())
            }
        };
        let kind = CallKind::Direct(DirectCall {
            peer,
            connected: false,
            phase,
        });
        current.call = Some(Call { id, kind });
        drop(current);
        self.changed.notify_waiters();
    }

    /// Ends the call `id` that rings because the user did not accept it.
    pub(super) fn refuse_prompt(
        &self,
        id: CallId,
        mut current: MutexGuard<'_, Current>,
        outcome: PromptOutcome,
    ) {
        let Some((peer, prompt)) = current.take_ringing(id) else {
            return;
        };
        let offer_id = prompt.offer.offer_id;
        // Before the slot is free, so the same offer on another session finds the answer.
        match &outcome {
            PromptOutcome::Declined => prompt.offers.declined(peer, offer_id),
            PromptOutcome::Unanswered => prompt.offers.unanswered(peer),
            PromptOutcome::Accepted | PromptOutcome::NotShown => {}
        }
        drop(current);
        self.changed.notify_waiters();
        match prompt.listener.1.send(outcome) {
            Err(PromptOutcome::Unanswered) => {
                info!(event = "parked_accept_transfer_expired", peer.id = %peer, offer.id = offer_id);
            }
            Err(outcome) => {
                info!(event = "parked_prompt_refused", peer.id = %peer, offer.id = offer_id, ?outcome);
            }
            Ok(()) => {}
        }
    }
}
