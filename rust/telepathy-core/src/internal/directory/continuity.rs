//! Offer continuity across a collision replacement: the pending outgoing offer
//! ID, a withdrawn offer still worth delivering and our dials still connecting.
use super::prompts::PARKED_ACCEPT_TRANSFER_TIMEOUT;
use iroh::PublicKey;
use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use tokio::sync::Notify;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

/// The offer id of the pending outgoing direct call, keyed by its call-slot generation.
#[derive(Clone, Default)]
pub(crate) struct OutgoingOffers {
    current: Arc<StdMutex<Option<(u64, u64)>>>,
}

impl OutgoingOffers {
    /// Returns the offer id for the pending outgoing call with slot `generation`. A call
    /// re-driven on a collision replacement keeps its generation and so its offer id;
    /// a new call gets a fresh one.
    pub(crate) fn offer_for(&self, generation: Option<u64>) -> u64 {
        let mut current = self.current.lock().unwrap();
        if let (Some(generation), Some((held, offer_id))) = (generation, *current)
            && held == generation
        {
            return offer_id;
        }
        let offer_id = Uuid::new_v4().as_u64_pair().0;
        if let Some(generation) = generation {
            *current = Some((generation, offer_id));
        }
        offer_id
    }
}

/// When the user hung up on an outgoing offer, per peer.
#[derive(Clone, Default)]
pub(crate) struct WithdrawnOffers {
    inner: Arc<StdMutex<HashMap<PublicKey, Instant>>>,
}

impl WithdrawnOffers {
    pub(crate) fn record(&self, peer: PublicKey) {
        self.inner.lock().unwrap().insert(peer, Instant::now());
    }

    /// Takes the withdrawal for `peer` if one is still worth sending: after the
    /// offer window the peer's parked prompt has expired on its own.
    pub(crate) fn take(&self, peer: PublicKey) -> bool {
        self.inner
            .lock()
            .unwrap()
            .remove(&peer)
            .is_some_and(|withdrawn_at| withdrawn_at.elapsed() < PARKED_ACCEPT_TRANSFER_TIMEOUT)
    }

    pub(crate) fn clear(&self, peer: PublicKey) {
        self.inner.lock().unwrap().remove(&peer);
    }

    pub(crate) fn clear_all(&self) {
        self.inner.lock().unwrap().clear();
    }
}

/// Our outbound direct dials that are still connecting, per peer.
#[derive(Clone, Default)]
pub(crate) struct InFlightDials {
    inner: Arc<(StdMutex<HashMap<PublicKey, usize>>, Notify)>,
}

/// Marks one outbound dial as connecting until dropped.
pub(crate) struct InFlightDial {
    dials: InFlightDials,
    peer: PublicKey,
}

impl InFlightDials {
    pub(crate) fn begin(&self, peer: PublicKey) -> InFlightDial {
        *self.inner.0.lock().unwrap().entry(peer).or_default() += 1;
        InFlightDial {
            dials: self.clone(),
            peer,
        }
    }

    pub(crate) fn in_flight(&self, peer: PublicKey) -> bool {
        self.inner.0.lock().unwrap().contains_key(&peer)
    }

    pub(crate) async fn wait_landed(&self, peer: PublicKey) {
        loop {
            let changed = self.inner.1.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if !self.in_flight(peer) {
                return;
            }
            changed.await;
        }
    }
}

impl Drop for InFlightDial {
    fn drop(&mut self) {
        let mut dials = self.dials.inner.0.lock().unwrap();
        if let Some(count) = dials.get_mut(&self.peer) {
            *count -= 1;
            if *count == 0 {
                dials.remove(&self.peer);
            }
        }
        drop(dials);
        self.dials.inner.1.notify_waiters();
    }
}
