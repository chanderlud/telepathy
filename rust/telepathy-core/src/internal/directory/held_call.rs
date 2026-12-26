//! An accepted call whose session went away, held for the caller to re-drive.
use crate::internal::Result;
use crate::internal::call::slot::{CallSlot, CallSlotSnapshot, CallSlotState};
use crate::internal::frontend_events::FrontendEvents;
use crate::internal::runtime::spawn_task;
use crate::types::CallState;
use iroh::PublicKey;
use std::sync::{Arc, Mutex as StdMutex};
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until};
use tracing::{info, warn};
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::{std::Instant, tokio::sleep_until};

/// An accepted call waiting for its offer on a replacement session. It keeps the
/// call slot in `AwaitingRedrive`, so nothing else can take the slot, and the
/// frontend keeps showing the call. The end the frontend would have heard is
/// delivered only if the wait fails.
#[derive(Clone)]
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
}

impl HeldCalls {
    pub(crate) fn new(call_slot: CallSlot) -> Self {
        Self {
            held: Default::default(),
            call_slot,
        }
    }

    /// Holds `call` until the caller re-drives it or its acceptance expires at
    /// `until`. Over a relay the caller's side can take seconds to finish the
    /// replacement, so nothing shorter is safe. Returns `false` when the call no longer
    /// owns the slot or the user hung up on it.
    ///
    /// The lock covers the slot's transition here and in [`Self::resume`], so a hang-up
    /// that finds the slot in `AwaitingRedrive` also finds the call.
    pub(crate) fn hold(&self, mut call: HeldCall, until: Instant) -> Result<bool> {
        let mut held = self.held.lock().unwrap();
        let Some(waiting) = self
            .call_slot
            .transition_if_match(call.owner, CallSlotState::AwaitingRedrive)?
        else {
            return Ok(false);
        };
        info!(event = "accepted_call_held", peer.id = %call.peer, offer.id = call.offer_id);
        call.owner = waiting;
        let generation = waiting.generation;
        *held = Some(call);
        drop(held);
        let held = self.clone();
        spawn_task(async move {
            sleep_until(until).await;
            held.end_if(|call| call.owner.generation == generation);
        });
        Ok(true)
    }

    /// Takes the held call over for `peer`'s re-driven `offer_id` and returns its
    /// slot, pending again under the same generation.
    pub(crate) fn resume(
        &self,
        peer: PublicKey,
        offer_id: u64,
    ) -> Result<Option<CallSlotSnapshot>> {
        let mut held = self.held.lock().unwrap();
        let Some(call) = held
            .as_ref()
            .filter(|call| call.peer == peer && call.offer_id == offer_id)
        else {
            return Ok(None);
        };
        let resumed = self
            .call_slot
            .transition_if_match(call.owner, CallSlotState::PendingIncoming)?;
        if resumed.is_some() {
            *held = None;
        }
        Ok(resumed)
    }

    /// Ends the held call `owner` because the local user hung up on it. The hang-up may
    /// arrive after that call ended, when a newer one is held.
    pub(crate) fn hang_up(&self, owner: CallSlotSnapshot) {
        self.end_if(|call| call.owner.generation == owner.generation);
    }

    /// Ends an accepted `call` that never connected on `session`. A replacement that
    /// already answers the same offer keeps the call and its slot. Returns whether the
    /// caller has to tell the frontend.
    pub(crate) fn end_unconnected(&self, session: Uuid, call: &HeldCall) -> Result<bool> {
        match self.call_slot.acceptance(call.peer, call.offer_id)? {
            Some((answering, _)) if answering != session => Ok(false),
            _ => self.call_slot.end(call.owner),
        }
    }

    /// The caller withdrew `offer_id`: a call that rings for it is over, no session may
    /// take an accepted call over with it any more, and one held for it ends.
    pub(crate) fn withdraw(&self, peer: PublicKey, offer_id: u64) {
        self.call_slot.withdraw_ringing(peer, offer_id);
        self.call_slot.withdraw_acceptance(peer, Some(offer_id));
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
        let Some(call) = self.take(matches) else {
            return;
        };
        info!(event = "held_call_ended", peer.id = %call.peer, offer.id = call.offer_id);
        match self.call_slot.end(call.owner) {
            Ok(true) => {
                let (message, remote) = call.notice;
                call.events
                    .call_state(CallState::CallEnded(message, remote));
            }
            Ok(false) => {}
            Err(error) => warn!(event = "held_call_release_failed", %error),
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
}

#[cfg(all(test, feature = "native"))]
mod tests {
    use super::*;
    use crate::internal::frontend_events::tests::{recorded_call_states, silent_events};
    use iroh::SecretKey;
    use std::sync::Barrier;
    use std::time::Duration;

    const OFFER: u64 = 0x6a1d_44c0_93be_7f25;

    /// The wait for the caller expires just after the user hung up and before
    /// `end_call` takes the call.
    #[tokio::test]
    async fn an_expired_wait_does_not_report_a_call_the_user_hung_up_on() {
        for hung_up in [false, true] {
            let (events, states) = recorded_call_states();
            let slot = CallSlot::default();
            let held = HeldCalls::new(slot.clone());
            let peer = SecretKey::generate().public();
            slot.try_acquire(CallSlotState::ActiveDirect, Some(peer))
                .unwrap();
            let owner = slot.snapshot().unwrap();
            let call = HeldCall {
                peer,
                offer_id: OFFER,
                owner,
                notice: (String::from("Session was stopped"), false),
                events: events.clone(),
            };
            assert!(held.hold(call, Instant::now()).unwrap());
            if hung_up {
                slot.hang_up(owner).unwrap();
            }

            slot.wait_for_release(owner).await.unwrap();

            tokio::task::yield_now().await;
            events.flush_invocations().await;
            assert_eq!(states.lock().unwrap().is_empty(), hung_up);
        }
    }

    /// The hang-up on the first call was preempted until a second one was held.
    #[tokio::test]
    async fn a_late_hang_up_leaves_a_newer_held_call_alone() {
        let slot = CallSlot::default();
        let held = HeldCalls::new(slot.clone());
        let peer = SecretKey::generate().public();
        let hold = || {
            slot.try_acquire(CallSlotState::ActiveDirect, Some(peer))
                .unwrap();
            let owner = slot.snapshot().unwrap();
            let call = HeldCall {
                peer,
                offer_id: OFFER,
                owner,
                notice: (String::from("Session was stopped"), false),
                events: silent_events(),
            };
            let until = Instant::now() + Duration::from_secs(10);
            assert!(held.hold(call, until).unwrap());
            owner
        };
        let first = hold();
        slot.hang_up(first).unwrap();
        held.end_peer(peer);
        let second = hold();

        held.hang_up(first);

        assert_eq!(slot.current(), CallSlotState::AwaitingRedrive);
        held.hang_up(second);
        assert_eq!(slot.current(), CallSlotState::Idle);
    }

    /// `end_call` marks the slot and then ends a call it found held. Run against the hold
    /// and the re-drive in every order the scheduler produces, it must never leave the
    /// call held or let it continue unmarked.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_hang_up_wins_against_a_hold_and_a_redrive_in_any_order() {
        let events = silent_events();
        for _ in 0..2_000 {
            let slot = CallSlot::default();
            let held = HeldCalls::new(slot.clone());
            let peer = SecretKey::generate().public();
            slot.try_acquire(CallSlotState::ActiveDirect, Some(peer))
                .unwrap();
            let owner = slot.snapshot().unwrap();
            let call = HeldCall {
                peer,
                offer_id: OFFER,
                owner,
                notice: (String::from("Session was stopped"), false),
                events: events.clone(),
            };
            let start = Arc::new(Barrier::new(2));
            let session = {
                let (held, start) = (held.clone(), Arc::clone(&start));
                tokio::task::spawn_blocking(move || {
                    let _runtime = tokio::runtime::Handle::current();
                    start.wait();
                    let until = Instant::now() + Duration::from_secs(10);
                    let was_held = held.hold(call, until).unwrap();
                    (was_held, held.resume(peer, OFFER).unwrap())
                })
            };
            start.wait();
            let hung_up = slot.hang_up(owner).unwrap().expect("the call is running");
            if hung_up.state == CallSlotState::AwaitingRedrive {
                held.hang_up(owner);
            }
            let (was_held, resumed) = session.await.unwrap();

            let state = slot.current();
            match (was_held, resumed) {
                // The controller still owns the slot and releases it.
                (false, _) => assert_eq!(state, CallSlotState::ActiveDirect),
                (true, None) => assert_eq!(state, CallSlotState::Idle),
                // The new session answers the offer and finds the hang-up.
                (true, Some(resumed)) => {
                    assert_eq!(state, CallSlotState::PendingIncoming);
                    assert!(slot.is_hung_up(resumed));
                }
            }
        }
    }
}
