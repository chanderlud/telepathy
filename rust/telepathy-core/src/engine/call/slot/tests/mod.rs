//! The rules of the call slot: who gets it, what a call in each state does with an event,
//! what the frontend hears, and that nothing issued for one call reaches the next.
mod acceptance;
mod callee;
mod claims;
mod endings;
mod own_calls;
mod prompts;

use super::current::Phase;
use super::{Activation, CallId, CallSlot, CallSlotState, EndNotice, Exclusive};
use crate::engine::directory::IncomingOffers;
use crate::engine::frontend_events::FrontendEvents;
use iroh::{PublicKey, SecretKey};
use std::time::Duration;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
use tokio::time::sleep;
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

const OFFER: u64 = 0x5f3a_9c1e_d2b4_8e07;
const TICK: Duration = Duration::from_millis(1);

impl Default for CallSlot {
    fn default() -> Self {
        Self::new(FrontendEvents::default())
    }
}

impl CallSlot {
    /// Puts an idle slot straight into a `state` that needs no prompt or acceptance, for
    /// tests that start from it.
    pub(crate) fn try_acquire(&self, state: CallSlotState, peer: Option<PublicKey>) -> bool {
        let phase = match state {
            CallSlotState::PendingOutgoing => Phase::Dialing { offer: None },
            CallSlotState::ActiveDirect => Phase::Active {
                session: Uuid::nil(),
                acceptance: None,
                hung_up: false,
            },
            CallSlotState::RoomCall => return self.acquire(Exclusive::Room).is_some(),
            CallSlotState::AudioTest => return self.acquire(Exclusive::AudioTest).is_some(),
            _ => panic!("{state:?} is reached through an offer"),
        };
        let mut current = self.lock();
        let idle = current.call.is_none();
        if idle {
            current.begin_direct(peer.expect("a direct call has a peer"), phase);
        }
        idle
    }

    /// Makes the user's acceptance of the held call expire `left` from now.
    pub(crate) fn shorten_acceptance(&self, left: Duration) -> Instant {
        let until = Instant::now() + left;
        let mut current = self.lock();
        let (_, direct) = current.direct().unwrap();
        direct.phase.acceptance().unwrap().until = Some(until);
        until
    }

    /// Starts the call `id` on `session`, for a caller whose offer the peer answered or a
    /// callee whose user accepted.
    fn activate_on(&self, id: CallId, session: Uuid) -> bool {
        self.activate(id, session, None, &IncomingOffers::default()) == Activation::Started
    }

    /// Releases the slot whoever owns it.
    pub(crate) fn release(&self) {
        let current = self.lock();
        self.finish(current, None);
    }
}

fn notice() -> EndNotice {
    ("Session was stopped".into(), false)
}

fn peer() -> PublicKey {
    SecretKey::generate().public()
}

/// Lets the prompt's task and the timers run, on the paused clock.
async fn settle_tasks() {
    sleep(TICK).await;
}
