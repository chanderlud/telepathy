//! Accept prompts parked across a collision replacement.
use super::prompt_limit::PromptLimits;
use crate::internal::HELLO_TIMEOUT;
use crate::internal::call::slot::{CallSlot, CallSlotSnapshot, CallSlotState};
use crate::internal::runtime::{JoinHandle, spawn_task};
use crate::internal::session::SessionState;
use iroh::PublicKey;
use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use tokio::sync::Notify;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until};
use tracing::{info, warn};
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::{std::Instant, tokio::sleep_until};

/// How long an accepted answer or a withdrawal stays worth delivering to a re-driven
/// offer; matches the callee's offer window.
pub(crate) const PARKED_ACCEPT_TRANSFER_TIMEOUT: std::time::Duration = HELLO_TIMEOUT;

/// The offer an accept prompt answers and when it expires.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PromptOffer {
    pub(crate) offer_id: u64,
    /// The offer's deadline, fixed when the callee first received it.
    pub(crate) deadline: Instant,
}

/// A pending accept prompt displaced when an outbound session-collision winner tore
/// down the session that owned the negotiation. The platform prompt stays open; the
/// replacement session's re-driven incoming negotiation adopts the handle.
pub(crate) struct PendingAcceptTransfer {
    id: Uuid,
    offer: PromptOffer,
    generation: Option<CallSlotSnapshot>,
    handle: JoinHandle<bool>,
    cancel: Arc<Notify>,
}

impl PendingAcceptTransfer {
    /// The open platform prompt and its cancellation, for the adopting session.
    pub(crate) fn into_prompt(self) -> (JoinHandle<bool>, Arc<Notify>) {
        (self.handle, self.cancel)
    }

    /// Cancels the prompt and releases the pending generation it retained.
    pub(crate) fn close(self, call_slot: &CallSlot) {
        if let Some(generation) = self.generation
            && let Err(error) = call_slot.release_if_match(generation)
        {
            warn!(event = "parked_accept_transfer_release_failed", ?error);
        }
        self.cancel.notify_one();
    }
}

#[derive(Clone, Default)]
pub(crate) struct PendingAcceptTransferRegistry {
    inner: Arc<StdMutex<HashMap<PublicKey, PendingAcceptTransfer>>>,
    limits: PromptLimits,
}

/// Owns a pending accept prompt while the session waits on it. Dropping the guard (the
/// surrounding negotiation select cancelled) parks the prompt for adoption by the
/// replacement session when this session was displaced by an outbound collision winner;
/// otherwise the prompt is cancelled as before. `disarm` on a resolved prompt keeps the
/// drop a no-op so a stale answer is never parked.
pub(crate) struct AcceptPromptGuard {
    registry: PendingAcceptTransferRegistry,
    call_slot: CallSlot,
    state: Arc<SessionState>,
    peer: PublicKey,
    offer: PromptOffer,
    generation: Option<CallSlotSnapshot>,
    handle: Option<JoinHandle<bool>>,
    cancel: Option<Arc<Notify>>,
}

impl AcceptPromptGuard {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        registry: PendingAcceptTransferRegistry,
        call_slot: CallSlot,
        state: Arc<SessionState>,
        peer: PublicKey,
        offer: PromptOffer,
        generation: Option<CallSlotSnapshot>,
        handle: JoinHandle<bool>,
        cancel: Arc<Notify>,
    ) -> Self {
        Self {
            registry,
            call_slot,
            state,
            peer,
            offer,
            generation,
            handle: Some(handle),
            cancel: Some(cancel),
        }
    }

    pub(crate) fn handle_mut(&mut self) -> &mut JoinHandle<bool> {
        self.handle
            .as_mut()
            .expect("accept prompt handle polled after disarm")
    }

    pub(crate) fn disarm(&mut self) {
        self.handle = None;
        self.cancel = None;
    }

    /// Parks the open prompt for adoption by the caller's replacement session,
    /// regardless of how this session ends.
    pub(crate) fn park_for_replacement(&mut self) {
        if let (Some(handle), Some(cancel)) = (self.handle.take(), self.cancel.take()) {
            self.registry.park(
                self.peer,
                self.offer,
                self.generation,
                handle,
                cancel,
                &self.call_slot,
            );
        }
    }
}

impl Drop for AcceptPromptGuard {
    fn drop(&mut self) {
        let (Some(handle), Some(cancel)) = (self.handle.take(), self.cancel.take()) else {
            return;
        };
        if self.state.was_replaced_by_outbound() {
            self.registry.park(
                self.peer,
                self.offer,
                self.generation,
                handle,
                cancel,
                &self.call_slot,
            );
        } else {
            cancel.notify_one();
        }
    }
}

impl PendingAcceptTransferRegistry {
    /// Whether a new prompt for `peer` may open now (see [`PromptLimits`]).
    pub(crate) fn may_open(&self, peer: PublicKey) -> bool {
        self.limits.open(peer, Instant::now())
    }

    /// Records that the user declined `peer`'s prompt or let it expire.
    pub(crate) fn declined(&self, peer: PublicKey) {
        self.limits.declined(peer, Instant::now());
    }

    /// Lets `peer` prompt again at once: the user accepted its call or called it.
    pub(crate) fn lift_limit(&self, peer: PublicKey) {
        self.limits.lift(peer);
    }

    pub(crate) fn park(
        &self,
        peer: PublicKey,
        offer: PromptOffer,
        generation: Option<CallSlotSnapshot>,
        handle: JoinHandle<bool>,
        cancel: Arc<Notify>,
        call_slot: &CallSlot,
    ) {
        let id = Uuid::new_v4();
        let previous = self.inner.lock().unwrap().insert(
            peer,
            PendingAcceptTransfer {
                id,
                offer,
                generation,
                handle,
                cancel,
            },
        );
        if let Some(previous) = previous {
            previous.cancel.notify_one();
        }
        // If no replacement session ever adopts the parked prompt (the caller hung up,
        // crashed, or its re-drive never arrives), the prompt and its retained pending
        // generation would leak: the prompt would stay open and the slot held forever.
        // Expire the transfer at the offer's own deadline, which parking does not
        // move.
        let registry = self.clone();
        let call_slot = call_slot.clone();
        spawn_task(async move {
            sleep_until(offer.deadline).await;
            let expired = {
                let mut transfers = registry.inner.lock().unwrap();
                transfers
                    .get(&peer)
                    .is_some_and(|transfer| transfer.id == id)
                    .then(|| transfers.remove(&peer))
                    .flatten()
            };
            if let Some(expired) = expired {
                info!(event = "parked_accept_transfer_expired", peer.id = %peer);
                registry.limits.declined(peer, Instant::now());
                expired.close(&call_slot);
            }
        });
    }

    /// Ends the call `owner` at `offer`'s deadline if it still rings, whichever session
    /// handles its prompt then, and also when none does.
    pub(crate) fn expire_at_deadline(
        &self,
        peer: PublicKey,
        offer: PromptOffer,
        owner: CallSlotSnapshot,
        call_slot: &CallSlot,
    ) {
        let registry = self.clone();
        let call_slot = call_slot.clone();
        spawn_task(async move {
            sleep_until(offer.deadline).await;
            registry.expire(peer, owner, &call_slot);
        });
    }

    /// Ends the call `owner` whose offer ran out unanswered. The first to get here counts
    /// it for the prompt pause.
    pub(crate) fn expire(&self, peer: PublicKey, owner: CallSlotSnapshot, call_slot: &CallSlot) {
        match call_slot.release_ringing(owner) {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                warn!(event = "ringing_call_expiry_failed", %error);
                return;
            }
        }
        self.declined(peer);
        let parked = self.inner.lock().unwrap().remove(&peer);
        if let Some(parked) = parked {
            info!(event = "parked_accept_transfer_expired", peer.id = %peer);
            parked.cancel.notify_one();
        }
    }

    /// Closes the parked prompt for `peer` when it answers `offer_id`, because the
    /// caller withdrew that offer, releasing the pending generation it retained.
    /// Returns whether one was parked.
    pub(crate) fn withdraw(&self, peer: PublicKey, offer_id: u64, call_slot: &CallSlot) -> bool {
        let transfer = {
            let mut transfers = self.inner.lock().unwrap();
            if !transfers
                .get(&peer)
                .is_some_and(|transfer| transfer.offer.offer_id == offer_id)
            {
                return false;
            }
            transfers.remove(&peer)
        };
        if let Some(transfer) = transfer {
            transfer.close(call_slot);
        }
        true
    }

    /// Takes the parked prompt for `peer` when it answers `offer_id` and the current
    /// slot still owns the same pending incoming generation; a stale transfer (a
    /// different offer, or the slot released or re-acquired by a different call) is
    /// cancelled and not adopted.
    pub(crate) fn take_valid(
        &self,
        peer: PublicKey,
        offer_id: u64,
        current: Option<CallSlotSnapshot>,
    ) -> Option<PendingAcceptTransfer> {
        let transfer = self.inner.lock().unwrap().remove(&peer)?;
        let valid = transfer.offer.offer_id == offer_id
            && match (&transfer.generation, current) {
                (Some(parked), Some(current)) => {
                    current.state == CallSlotState::PendingIncoming
                        && current.direct_peer == Some(peer)
                        && current.generation == parked.generation
                }
                // the parked negotiation matched a simultaneous-dial outgoing generation;
                // adoption only makes sense while the slot is still pending for this peer
                (None, Some(current)) => {
                    matches!(
                        current.state,
                        CallSlotState::PendingIncoming | CallSlotState::PendingOutgoing
                    ) && current.direct_peer == Some(peer)
                }
                _ => false,
            };
        if valid {
            Some(transfer)
        } else {
            transfer.cancel.notify_one();
            None
        }
    }

    pub(crate) fn cancel_all(&self) {
        let transfers: Vec<_> = self.inner.lock().unwrap().drain().map(|(_, t)| t).collect();
        for transfer in transfers {
            transfer.cancel.notify_one();
        }
    }

    /// Cancels the prompt parked for `peer`, if any.
    pub(crate) fn cancel_peer(&self, peer: PublicKey) {
        let transfer = self.inner.lock().unwrap().remove(&peer);
        if let Some(transfer) = transfer {
            transfer.cancel.notify_one();
        }
    }

    pub(crate) fn holds(&self, peer: PublicKey) -> bool {
        self.inner.lock().unwrap().contains_key(&peer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh::SecretKey;
    use std::time::Duration;
    use tokio::time::timeout;

    const OFFER: u64 = 0x7e1e_9a0d_0000_0001;

    fn offer(offer_id: u64) -> PromptOffer {
        PromptOffer {
            offer_id,
            deadline: Instant::now() + HELLO_TIMEOUT,
        }
    }

    fn parked_prompt() -> (JoinHandle<bool>, Arc<Notify>) {
        let cancel = Arc::new(Notify::new());
        let waiter = Arc::clone(&cancel);
        let handle = tokio::spawn(async move {
            waiter.notified().await;
            false
        });
        (handle, cancel)
    }

    #[tokio::test]
    async fn park_replacing_previous_cancels_previous_prompt() {
        let registry = PendingAcceptTransferRegistry::default();
        let call_slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        let (first_handle, first_cancel) = parked_prompt();
        let (second_handle, _second_cancel) = parked_prompt();

        registry.park(
            peer,
            offer(OFFER),
            None,
            first_handle,
            first_cancel.clone(),
            &call_slot,
        );
        registry.park(
            peer,
            offer(OFFER),
            None,
            second_handle,
            Arc::new(Notify::new()),
            &call_slot,
        );

        timeout(Duration::from_secs(1), first_cancel.notified())
            .await
            .expect("a newer park must cancel the displaced prompt");
    }

    #[tokio::test]
    async fn take_valid_adopts_matching_pending_incoming_generation() {
        let registry = PendingAcceptTransferRegistry::default();
        let call_slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        call_slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingIncoming, peer)
            .unwrap();
        let owner = call_slot.snapshot().unwrap();
        let (handle, _cancel) = parked_prompt();

        registry.park(
            peer,
            offer(OFFER),
            Some(owner),
            handle,
            Arc::new(Notify::new()),
            &call_slot,
        );

        let adopted = registry.take_valid(peer, OFFER, call_slot.snapshot().ok());
        assert!(
            adopted.is_some(),
            "a matching pending incoming generation must adopt the parked prompt"
        );
    }

    #[tokio::test]
    async fn take_valid_cancels_stale_generation_after_slot_reacquire() {
        let registry = PendingAcceptTransferRegistry::default();
        let call_slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        call_slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingIncoming, peer)
            .unwrap();
        let stale = call_slot.snapshot().unwrap();
        let (handle, cancel) = parked_prompt();
        registry.park(
            peer,
            offer(OFFER),
            Some(stale),
            handle,
            cancel.clone(),
            &call_slot,
        );

        call_slot.release_if_match(stale).unwrap();
        call_slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingIncoming, peer)
            .unwrap();

        let adopted = registry.take_valid(peer, OFFER, call_slot.snapshot().ok());
        assert!(
            adopted.is_none(),
            "a re-acquired slot owns a different generation; the stale prompt must not transfer"
        );
        timeout(Duration::from_secs(1), cancel.notified())
            .await
            .expect("the stale parked prompt must be cancelled");
    }

    #[tokio::test]
    async fn take_valid_cancels_parked_prompt_when_slot_is_idle() {
        let registry = PendingAcceptTransferRegistry::default();
        let call_slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        call_slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingIncoming, peer)
            .unwrap();
        let released = call_slot.snapshot().unwrap();
        let (handle, cancel) = parked_prompt();
        registry.park(
            peer,
            offer(OFFER),
            Some(released),
            handle,
            cancel.clone(),
            &call_slot,
        );

        call_slot.release_if_match(released).unwrap();

        let adopted = registry.take_valid(peer, OFFER, call_slot.snapshot().ok());
        assert!(
            adopted.is_none(),
            "an idle slot cannot back the parked prompt's generation"
        );
        timeout(Duration::from_secs(1), cancel.notified())
            .await
            .expect("the orphaned parked prompt must be cancelled");
    }

    #[tokio::test]
    async fn take_valid_none_generation_requires_pending_slot_for_peer() {
        let registry = PendingAcceptTransferRegistry::default();
        let call_slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        let other = SecretKey::generate().public();
        let (handle, cancel) = parked_prompt();
        registry.park(peer, offer(OFFER), None, handle, cancel, &call_slot);

        call_slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, other)
            .unwrap();
        let adopted = registry.take_valid(peer, OFFER, call_slot.snapshot().ok());
        assert!(
            adopted.is_none(),
            "a slot pending for a different peer must not adopt the parked prompt"
        );

        let (handle, _cancel) = parked_prompt();
        registry.park(
            peer,
            offer(OFFER),
            None,
            handle,
            Arc::new(Notify::new()),
            &call_slot,
        );
        call_slot
            .release_if_match(call_slot.snapshot().unwrap())
            .unwrap();
        call_slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, peer)
            .unwrap();
        let adopted = registry.take_valid(peer, OFFER, call_slot.snapshot().ok());
        assert!(
            adopted.is_some(),
            "a simultaneous-dial pending slot for the peer must adopt the parked prompt"
        );
    }
}

#[cfg(test)]
mod offer_scope_tests {
    use super::*;
    use iroh::SecretKey;
    use std::time::Duration;
    use tokio::time::timeout;

    const PARKED_OFFER: u64 = 0x5eed_0ff3_0000_0001;
    const OTHER_OFFER: u64 = 0x5eed_0ff3_0000_0002;

    fn park_pending_incoming(
        registry: &PendingAcceptTransferRegistry,
        call_slot: &CallSlot,
        peer: PublicKey,
    ) -> Arc<Notify> {
        call_slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingIncoming, peer)
            .unwrap();
        let cancel = Arc::new(Notify::new());
        let waiter = Arc::clone(&cancel);
        let handle = tokio::spawn(async move {
            waiter.notified().await;
            false
        });
        registry.park(
            peer,
            PromptOffer {
                offer_id: PARKED_OFFER,
                deadline: Instant::now() + HELLO_TIMEOUT,
            },
            call_slot.snapshot().ok(),
            handle,
            Arc::clone(&cancel),
            call_slot,
        );
        cancel
    }

    #[tokio::test]
    async fn withdrawing_another_offer_keeps_the_parked_prompt() {
        let registry = PendingAcceptTransferRegistry::default();
        let call_slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        let cancel = park_pending_incoming(&registry, &call_slot, peer);

        assert!(!registry.withdraw(peer, OTHER_OFFER, &call_slot));
        assert!(
            registry.holds(peer),
            "another offer's withdrawal must not close it"
        );
        assert_eq!(call_slot.current(), CallSlotState::PendingIncoming);

        assert!(registry.withdraw(peer, PARKED_OFFER, &call_slot));
        timeout(Duration::from_secs(1), cancel.notified())
            .await
            .expect("withdrawing the parked offer cancels its prompt");
        assert_eq!(call_slot.current(), CallSlotState::Idle);
    }

    #[tokio::test]
    async fn a_redriven_hello_for_another_offer_does_not_adopt_the_parked_prompt() {
        let registry = PendingAcceptTransferRegistry::default();
        let call_slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        let cancel = park_pending_incoming(&registry, &call_slot, peer);

        let adopted = registry.take_valid(peer, OTHER_OFFER, call_slot.snapshot().ok());
        assert!(
            adopted.is_none(),
            "a different offer is a new call and prompts"
        );
        timeout(Duration::from_secs(1), cancel.notified())
            .await
            .expect("the parked prompt for the abandoned offer is cancelled");
    }
}
