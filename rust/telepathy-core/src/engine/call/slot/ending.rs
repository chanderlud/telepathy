//! The end of a call, by the user, the peer or the loss of its session.

use super::current::{CallKind, Current, DirectCall, Phase};
use super::{CallId, CallSlot, EndNotice, PromptOutcome};
use crate::engine::call::session_stopped_notice;
use crate::engine::directory::IncomingOffers;
use crate::engine::error::CallEndMessage;
use crate::engine::session::messages::GoodbyeReason;
use crate::types::CallState;
use iroh::PublicKey;
use std::sync::MutexGuard;
use tracing::{debug, info};

impl CallSlot {
    /// Ends the call that holds the slot. The frontend hears nothing without a `notice`,
    /// after a hang-up, or of a call that only rang, which closes with its prompt. A held
    /// call ends with the notice it was held with.
    pub(super) fn finish(&self, mut current: MutexGuard<'_, Current>, notice: Option<EndNotice>) {
        let Some(call) = current.call.take() else {
            return;
        };
        let id = call.id;
        let notice = match call.kind {
            CallKind::Direct(DirectCall { peer, phase, .. }) => match phase {
                Phase::Ringing(_) => {
                    self.events.incoming_call_closed(id);
                    None
                }
                Phase::Held { notice: held, .. } => {
                    info!(event = "held_call_ended", peer.id = %peer);
                    notice.and(Some(held))
                }
                Phase::Active { hung_up: true, .. } => None,
                _ => notice,
            },
            CallKind::Exclusive(_) => notice,
        };
        if let Some((message, remote)) = notice {
            self.events
                .call_state(id, CallState::CallEnded(message, remote));
        }
        #[cfg(target_family = "wasm")]
        let input = current.web_input.take();
        // Closing the input calls into the browser, so the lock goes first.
        drop(current);
        #[cfg(target_family = "wasm")]
        drop(input);
        self.changed.notify_waiters();
    }

    /// Ends the call `id` if it still holds the slot, and returns whether it did. `None`
    /// is for an end the frontend already knows or never has to. Call this only after the
    /// call's audio and video have stopped, because a frontend reacting to the notice can
    /// place the next call at once.
    pub(crate) fn end(&self, id: CallId, notice: Option<EndNotice>) -> bool {
        let current = self.lock();
        let owned = current.is_current(id);
        if owned {
            self.finish(current, notice);
        } else {
            debug!(event = "call_end_skipped_not_owner", ?id, current = ?current.snapshot());
        }
        owned
    }

    /// The user hangs up on the call `id`. An active call ends once its controller has
    /// stopped it. An offer that a session sent goes to `withdraw` under the lock,
    /// because a session that replaces the current one may have to deliver the
    /// withdrawal.
    pub(crate) fn hang_up(&self, id: CallId, withdraw: impl FnOnce(PublicKey, u64)) {
        let mut current = self.lock();
        let Some(direct) = current.direct_call(id) else {
            return;
        };
        match &mut direct.phase {
            Phase::Active { hung_up, .. } => {
                *hung_up = true;
                drop(current);
                self.changed.notify_waiters();
            }
            Phase::Ringing(_) => {
                self.events.incoming_call_closed(id);
                self.refuse_prompt(id, current, PromptOutcome::Declined);
            }
            Phase::Dialing { offer: Some(offer) } if offer.sent => {
                withdraw(direct.peer, offer.id);
                self.finish(current, None);
            }
            _ => self.finish(current, None),
        }
    }

    /// The caller withdrew `offer_id`. A call that rings or waits for it ends here, and
    /// the controller of an active one ends it, see [`Self::withdrawal`]. `offers` learns
    /// of it while the slot is locked, so a session that claims the offer finds either
    /// both or neither.
    pub(crate) fn withdraw(&self, peer: PublicKey, offer_id: u64, offers: &IncomingOffers) {
        let mut current = self.lock();
        offers.withdraw(peer, offer_id);
        if let Some((_, direct)) = current.direct_with(peer)
            && let Some(acceptance) = direct.phase.acceptance()
            && acceptance.offer_id == offer_id
        {
            acceptance.withdrawn = true;
        }
        self.end_offered(current, peer, offer_id);
        self.changed.notify_waiters();
    }

    /// The caller hung up on `offer_id` with a goodbye, which names no offer and can
    /// belong to an earlier call. So unlike after [`Self::withdraw`], the caller may
    /// still send the offer again.
    pub(crate) fn caller_left(&self, peer: PublicKey, offer_id: u64) {
        self.end_offered(self.lock(), peer, offer_id);
    }

    fn end_offered(&self, mut current: MutexGuard<'_, Current>, peer: PublicKey, offer_id: u64) {
        let Some((_, direct)) = current.direct_with(peer) else {
            return;
        };
        let over = match &mut direct.phase {
            Phase::Ringing(prompt) => prompt.offer.offer_id == offer_id,
            phase => {
                let unconnected = matches!(phase, Phase::Accepted(_) | Phase::Held { .. });
                match phase.acceptance() {
                    Some(acceptance) if acceptance.offer_id == offer_id => {
                        acceptance.until = None;
                        unconnected
                    }
                    _ => false,
                }
            }
        };
        if over {
            let message = CallEndMessage::from_goodbye_reason(GoodbyeReason::None);
            self.finish(current, Some((message.into_string(), true)));
        }
    }

    /// Ends the call that rings for `peer`, only the call `id` if given.
    pub(crate) fn end_ringing(&self, peer: PublicKey, id: Option<CallId>) {
        let mut current = self.lock();
        let rings = current.direct_with(peer).is_some_and(|(ringing, direct)| {
            matches!(direct.phase, Phase::Ringing(_)) && id.is_none_or(|id| id == ringing)
        });
        if rings {
            self.finish(current, Some(session_stopped_notice()));
        }
    }

    /// Ends the direct call with `peer`, or with anyone, unless a controller runs it. That one
    /// cannot be held any more. The contact is gone, or the iteration drains.
    pub(crate) fn abandon(&self, peer: Option<PublicKey>) {
        let mut current = self.lock();
        let Some((_, direct)) = current.direct() else {
            return;
        };
        if peer.is_some_and(|peer| peer != direct.peer) {
            return;
        }
        if let Phase::Active { acceptance, .. } = &mut direct.phase {
            if let Some(acceptance) = acceptance {
                acceptance.until = None;
            }
        } else {
            self.finish(current, Some(session_stopped_notice()));
        }
    }
}
