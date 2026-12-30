//! The call slot: the one call the user can be in. Rooms, audio tests and identity
//! switches take it too. Every fact about a call changes under one lock and goes away
//! with the call.
mod active;
mod current;
mod ending;
mod hold;
mod incoming;
mod lease;
mod own_call;
mod prompt;
#[cfg(target_family = "wasm")]
mod web_input;

pub(crate) use active::Activation;
pub(crate) use incoming::IncomingClaim;
pub(crate) use lease::{CallSlotLease, Exclusive};
pub(crate) use own_call::{OwnOffer, StartedCall};
pub(crate) use prompt::{PendingAnswer, PromptOffer, PromptOutcome};

use crate::engine::frontend_events::FrontendEvents;
use current::{CallKind, Current};
use iroh::PublicKey;
use std::sync::{Arc, Mutex as StdMutex, MutexGuard, PoisonError};
use tokio::sync::Notify;

/// What the user hears when a call ends: the message, and whether the remote side caused it.
pub(crate) type EndNotice = (String, bool);

/// What holds the slot, as others see it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CallSlotState {
    Idle,
    PendingIncoming,
    PendingOutgoing,
    ActiveDirect,
    /// Held for an accepted call whose session went away, until the caller
    /// re-drives it on a replacement or the wait ends.
    AwaitingRedrive,
    RoomCall,
    AudioTest,
    /// Held while prepared identity switching owns the call slot.
    IdentitySwitch,
}

/// Names one call from when it takes the slot until it ends. A simultaneous dial and a hold
/// keep it, so whoever carries it can tell its own call from a later one with the same peer.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct CallId(pub(crate) u32);

/// What held the slot at one moment. `generation` is the [`CallId`] of the call, or of the
/// last one while the slot is idle.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CallSlotSnapshot {
    pub state: CallSlotState,
    pub direct_peer: Option<PublicKey>,
    pub generation: u32,
}

impl CallSlotSnapshot {
    pub(crate) fn id(&self) -> CallId {
        CallId(self.generation)
    }
}

#[derive(Clone)]
pub struct CallSlot {
    current: Arc<StdMutex<Current>>,
    /// Notified on every change of the call.
    changed: Arc<Notify>,
    /// Call states are emitted while the slot is locked. The frontend cannot tell which call
    /// one belongs to, so it has to hear a call's last one before the next call's first.
    /// Emitting queues the state and never waits or calls back into the slot.
    events: FrontendEvents,
}

impl CallSlot {
    pub(crate) fn new(events: FrontendEvents) -> Self {
        Self {
            events,
            current: Arc::new(StdMutex::new(Current {
                last_id: 0,
                call: None,
                #[cfg(target_family = "wasm")]
                web_input: None,
            })),
            changed: Arc::new(Notify::new()),
        }
    }

    /// Nothing done under this lock waits, and the offer registries, whose locks are
    /// taken under it, never take this one. A panic leaves the old call, the new one or
    /// none, and later callers can go on from each of these.
    fn lock(&self) -> MutexGuard<'_, Current> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn current(&self) -> CallSlotState {
        self.snapshot().state
    }

    pub fn snapshot(&self) -> CallSlotSnapshot {
        self.lock().snapshot()
    }

    pub(crate) fn is_current(&self, id: CallId) -> bool {
        self.lock().is_current(id)
    }

    /// Takes an idle slot for `holder`. Returns `None` when a call or anything else holds it.
    pub(crate) fn acquire(&self, holder: Exclusive) -> Option<CallId> {
        let mut current = self.lock();
        let idle = current.call.is_none();
        idle.then(|| current.begin(CallKind::Exclusive(holder)))
    }

    /// Waits until the call that held the slot when `owner` was observed is over.
    pub async fn wait_for_release(&self, owner: CallSlotSnapshot) {
        self.wait_until_over(owner.id()).await;
    }

    pub(crate) async fn wait_until_over(&self, id: CallId) {
        self.wait_until(|current| !current.is_current(id)).await;
    }

    /// Waits until the slot is no longer exactly `expected`.
    pub(crate) async fn wait_for_change(&self, expected: CallSlotSnapshot) {
        self.wait_until(|current| current.snapshot() != expected)
            .await;
    }

    async fn wait_until(&self, mut condition: impl FnMut(&mut Current) -> bool) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if condition(&mut self.lock()) {
                return;
            }
            changed.await;
        }
    }
}

#[cfg(test)]
mod tests;
