//! Accept prompts parked across a collision replacement and answers kept for a
//! re-driven offer.
use crate::internal::HELLO_TIMEOUT;
use crate::internal::call::slot::{CallSlot, CallSlotSnapshot, CallSlotState};
use crate::internal::runtime::{JoinHandle, spawn_task};
use crate::internal::session::SessionState;
use iroh::PublicKey;
use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use tokio::sync::Notify;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep};
use tracing::{info, warn};
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::{std::Instant, tokio::sleep};

/// How long a parked accept prompt waits for adoption before expiring; matches the
/// caller's own offer window, after which no re-driven Hello can legitimately arrive.
pub(crate) const PARKED_ACCEPT_TRANSFER_TIMEOUT: std::time::Duration = HELLO_TIMEOUT;

/// A pending accept prompt displaced when an outbound session-collision winner tore
/// down the session that owned the negotiation. The platform prompt stays open; the
/// replacement session's re-driven incoming negotiation adopts the handle.
pub(crate) struct PendingAcceptTransfer {
    id: Uuid,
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
}

/// The user's accepted answer to one of a peer's call offers.
pub(crate) struct AcceptedAnswer {
    offer_id: u64,
    accepted_at: Instant,
}

#[derive(Clone, Default)]
pub(crate) struct AcceptedAnswerRegistry {
    inner: Arc<StdMutex<HashMap<PublicKey, AcceptedAnswer>>>,
}

impl AcceptedAnswerRegistry {
    /// Records that the user accepted `peer`'s offer `offer_id`.
    pub(crate) fn record(&self, peer: PublicKey, offer_id: u64) {
        self.inner.lock().unwrap().insert(
            peer,
            AcceptedAnswer {
                offer_id,
                accepted_at: Instant::now(),
            },
        );
    }

    /// Takes the answer for `peer` and reports whether it answers `offer_id`: the same
    /// offer re-driven after a collision replaced the session it was accepted on,
    /// within the caller's offer window. A different offer is a new call and prompts.
    pub(crate) fn take_matching(&self, peer: PublicKey, offer_id: u64) -> bool {
        let Some(answer) = self.inner.lock().unwrap().remove(&peer) else {
            return false;
        };
        answer.offer_id == offer_id && answer.accepted_at.elapsed() < PARKED_ACCEPT_TRANSFER_TIMEOUT
    }

    pub(crate) fn clear(&self) {
        self.inner.lock().unwrap().clear();
    }

    pub(crate) fn clear_peer(&self, peer: PublicKey) {
        self.inner.lock().unwrap().remove(&peer);
    }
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
    generation: Option<CallSlotSnapshot>,
    handle: Option<JoinHandle<bool>>,
    cancel: Option<Arc<Notify>>,
}

impl AcceptPromptGuard {
    pub(crate) fn new(
        registry: PendingAcceptTransferRegistry,
        call_slot: CallSlot,
        state: Arc<SessionState>,
        peer: PublicKey,
        generation: Option<CallSlotSnapshot>,
        handle: JoinHandle<bool>,
        cancel: Arc<Notify>,
    ) -> Self {
        Self {
            registry,
            call_slot,
            state,
            peer,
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
            self.registry
                .park(self.peer, self.generation, handle, cancel, &self.call_slot);
        }
    }
}

impl Drop for AcceptPromptGuard {
    fn drop(&mut self) {
        let (Some(handle), Some(cancel)) = (self.handle.take(), self.cancel.take()) else {
            return;
        };
        if self.state.was_replaced_by_outbound() {
            self.registry
                .park(self.peer, self.generation, handle, cancel, &self.call_slot);
        } else {
            cancel.notify_one();
        }
    }
}

impl PendingAcceptTransferRegistry {
    pub(crate) fn park(
        &self,
        peer: PublicKey,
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
        // Expire the transfer once the caller's own offer window has elapsed.
        let registry = self.clone();
        let call_slot = call_slot.clone();
        spawn_task(async move {
            sleep(PARKED_ACCEPT_TRANSFER_TIMEOUT).await;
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
                expired.close(&call_slot);
            }
        });
    }

    /// Closes the parked prompt for `peer` because the caller withdrew its offer,
    /// releasing the pending generation it retained. Returns whether one was parked.
    pub(crate) fn withdraw(&self, peer: PublicKey, call_slot: &CallSlot) -> bool {
        let Some(transfer) = self.inner.lock().unwrap().remove(&peer) else {
            return false;
        };
        transfer.close(call_slot);
        true
    }

    /// Takes the parked prompt for `peer` when the current slot still owns the same
    /// pending incoming generation; a stale transfer (slot released or re-acquired by
    /// a different call) is cancelled and not adopted.
    pub(crate) fn take_valid(
        &self,
        peer: PublicKey,
        current: Option<CallSlotSnapshot>,
    ) -> Option<PendingAcceptTransfer> {
        let transfer = self.inner.lock().unwrap().remove(&peer)?;
        let valid = match (&transfer.generation, current) {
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

        registry.park(peer, None, first_handle, first_cancel.clone(), &call_slot);
        registry.park(
            peer,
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
            Some(owner),
            handle,
            Arc::new(Notify::new()),
            &call_slot,
        );

        let adopted = registry.take_valid(peer, call_slot.snapshot().ok());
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
        registry.park(peer, Some(stale), handle, cancel.clone(), &call_slot);

        call_slot.release_if_match(stale).unwrap();
        call_slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingIncoming, peer)
            .unwrap();

        let adopted = registry.take_valid(peer, call_slot.snapshot().ok());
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
        registry.park(peer, Some(released), handle, cancel.clone(), &call_slot);

        call_slot.release_if_match(released).unwrap();

        let adopted = registry.take_valid(peer, call_slot.snapshot().ok());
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
        registry.park(peer, None, handle, cancel, &call_slot);

        call_slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, other)
            .unwrap();
        let adopted = registry.take_valid(peer, call_slot.snapshot().ok());
        assert!(
            adopted.is_none(),
            "a slot pending for a different peer must not adopt the parked prompt"
        );

        let (handle, _cancel) = parked_prompt();
        registry.park(peer, None, handle, Arc::new(Notify::new()), &call_slot);
        call_slot
            .release_if_match(call_slot.snapshot().unwrap())
            .unwrap();
        call_slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, peer)
            .unwrap();
        let adopted = registry.take_valid(peer, call_slot.snapshot().ok());
        assert!(
            adopted.is_some(),
            "a simultaneous-dial pending slot for the peer must adopt the parked prompt"
        );
    }
}
