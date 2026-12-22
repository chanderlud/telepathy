//! An accepted call whose session went away, held for the caller to re-drive.
use super::continuity::IncomingOffers;
use crate::internal::call::slot::{CallSlot, CallSlotSnapshot, CallSlotState};
use crate::internal::frontend_events::FrontendEvents;
use crate::internal::runtime::spawn_task;
use crate::types::CallState;
use iroh::PublicKey;
use std::sync::{Arc, Mutex as StdMutex};
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until};
use tracing::{info, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::{std::Instant, tokio::sleep_until};

/// An accepted call waiting for its offer on a replacement session. It keeps the
/// call slot in `AwaitingRedrive`, so nothing else can take the slot, and the
/// frontend keeps showing the call. The end the frontend would have heard is
/// delivered only if the wait fails.
pub(crate) struct HeldCall {
    pub(crate) peer: PublicKey,
    pub(crate) offer_id: u64,
    /// The slot while it waits.
    pub(crate) owner: CallSlotSnapshot,
    /// The end message, and whether the remote side caused it.
    pub(crate) notice: (String, bool),
    pub(crate) events: FrontendEvents,
}

/// The held call, if any. There is one call slot, so there is at most one.
/// Whoever takes the call out resolves it, which happens exactly once.
#[derive(Clone)]
pub(crate) struct HeldCalls {
    held: Arc<StdMutex<Option<HeldCall>>>,
    call_slot: CallSlot,
    offers: IncomingOffers,
}

impl HeldCalls {
    pub(crate) fn new(call_slot: CallSlot, offers: IncomingOffers) -> Self {
        Self {
            held: Default::default(),
            call_slot,
            offers,
        }
    }

    /// Holds `call` until the caller re-drives it or its acceptance expires at
    /// `until`. Over a relay the caller's side can take seconds to finish the
    /// replacement, so nothing shorter is safe.
    pub(crate) fn hold(&self, call: HeldCall, until: Instant) {
        info!(event = "accepted_call_held", peer.id = %call.peer, offer.id = call.offer_id);
        let generation = call.owner.generation;
        *self.held.lock().unwrap() = Some(call);
        let held = self.clone();
        spawn_task(async move {
            sleep_until(until).await;
            held.end_if(|call| call.owner.generation == generation);
        });
    }

    /// Takes the held call over for `peer`'s re-driven `offer_id` and returns its
    /// slot, pending again under the same generation.
    pub(crate) fn resume(&self, peer: PublicKey, offer_id: u64) -> Option<CallSlotSnapshot> {
        let call = self.take(|call| call.peer == peer && call.offer_id == offer_id)?;
        match self
            .call_slot
            .transition_if_match(call.owner, CallSlotState::PendingIncoming)
        {
            Ok(resumed) => resumed,
            Err(error) => {
                warn!(event = "held_call_resume_failed", %error);
                None
            }
        }
    }

    /// Ends the held call because the local user hung up, which the frontend
    /// already knows. Returns whether a call was held.
    pub(crate) fn hang_up(&self) -> bool {
        let Some(call) = self.take(|_| true) else {
            return false;
        };
        self.release(&call);
        true
    }

    /// Ends the held call when the caller withdraws its offer.
    pub(crate) fn withdraw(&self, peer: PublicKey, offer_id: u64) {
        self.end_if(|call| call.peer == peer && call.offer_id == offer_id);
    }

    /// Ends the call held for `peer`.
    pub(crate) fn end_peer(&self, peer: PublicKey) {
        self.end_if(|call| call.peer == peer);
    }

    /// Ends any held call.
    pub(crate) fn end_all(&self) {
        self.end_if(|_| true);
    }

    /// Ends the held call if it matches and tells the frontend, after the slot is
    /// free so a frontend reacting to it can place the next call.
    fn end_if(&self, matches: impl FnOnce(&HeldCall) -> bool) {
        if let Some(call) = self.take(matches) {
            info!(event = "held_call_ended", peer.id = %call.peer, offer.id = call.offer_id);
            self.release(&call);
            let (message, remote) = call.notice;
            call.events
                .call_state(CallState::CallEnded(message, remote));
        }
    }

    fn take(&self, matches: impl FnOnce(&HeldCall) -> bool) -> Option<HeldCall> {
        let mut held = self.held.lock().unwrap();
        if held.as_ref().is_some_and(matches) {
            held.take()
        } else {
            None
        }
    }

    fn release(&self, call: &HeldCall) {
        self.offers.retire_acceptance(call.peer, call.offer_id);
        if let Err(error) = self.call_slot.release_if_match(call.owner) {
            warn!(event = "held_call_release_failed", %error);
        }
    }
}
