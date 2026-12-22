//! Offer continuity across a collision replacement: the pending outgoing offer
//! and its deadline, withdrawn offers still worth delivering, the callee's
//! record of each peer's offers and our dials still connecting.
use super::prompts::PARKED_ACCEPT_TRANSFER_TIMEOUT;
use crate::internal::HELLO_TIMEOUT;
use iroh::PublicKey;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::sync::Notify;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

/// The pending outgoing direct call's offer: its id and the caller's deadline,
/// fixed at the first `Hello` write.
#[derive(Clone, Copy)]
struct OutgoingOffer {
    generation: u64,
    offer_id: u64,
    deadline: Option<Instant>,
}

/// The offer of the pending outgoing direct call, keyed by its call-slot generation.
#[derive(Clone, Default)]
pub(crate) struct OutgoingOffers {
    current: Arc<StdMutex<Option<OutgoingOffer>>>,
}

impl OutgoingOffers {
    /// Returns the offer id for the pending outgoing call with slot `generation`. A call
    /// re-driven on a collision replacement keeps its generation and so its offer id;
    /// a new call gets a fresh one.
    pub(crate) fn offer_for(&self, generation: Option<u64>) -> u64 {
        let mut current = self.current.lock().unwrap();
        if let (Some(generation), Some(held)) = (generation, *current)
            && held.generation == generation
        {
            return held.offer_id;
        }
        let offer_id = Uuid::new_v4().as_u64_pair().0;
        if let Some(generation) = generation {
            *current = Some(OutgoingOffer {
                generation,
                offer_id,
                deadline: None,
            });
        }
        offer_id
    }

    /// The caller's deadline for `offer_id`: `window` from the first call, which the
    /// caller makes right after its first `Hello` write, and the same instant for a
    /// re-drive of the same offer. Offers that are not tracked (room calls) get a
    /// deadline from now.
    pub(crate) fn deadline_for(&self, offer_id: u64, window: Duration) -> Instant {
        let mut current = self.current.lock().unwrap();
        match current.as_mut() {
            Some(held) if held.offer_id == offer_id => {
                *held.deadline.get_or_insert_with(|| Instant::now() + window)
            }
            _ => Instant::now() + window,
        }
    }

    /// The caller's deadline for `offer_id`, if an earlier `Hello` for it was written.
    pub(crate) fn recorded_deadline(&self, offer_id: u64) -> Option<Instant> {
        self.current
            .lock()
            .unwrap()
            .filter(|held| held.offer_id == offer_id)
            .and_then(|held| held.deadline)
    }

    /// The offer id of the pending outgoing call with slot `generation`, once its
    /// negotiation has assigned one.
    pub(crate) fn offer_id_for(&self, generation: u64) -> Option<u64> {
        self.current
            .lock()
            .unwrap()
            .filter(|held| held.generation == generation)
            .map(|held| held.offer_id)
    }
}

/// Offers the user hung up on, per peer, with when they were withdrawn. A
/// replacement session sends a `Withdraw` for each, because the hang-up may never
/// have reached the peer while a collision replaced the session that carried it.
#[derive(Clone, Default)]
pub(crate) struct WithdrawnOffers {
    inner: Arc<StdMutex<HashMap<PublicKey, Vec<Withdrawal>>>>,
}

/// An offer id and when the user withdrew it.
type Withdrawal = (u64, Instant);

impl WithdrawnOffers {
    pub(crate) fn record(&self, peer: PublicKey, offer_id: u64) {
        let mut inner = self.inner.lock().unwrap();
        let withdrawn = inner.entry(peer).or_default();
        withdrawn.retain(|(held, at)| {
            *held != offer_id && at.elapsed() < PARKED_ACCEPT_TRANSFER_TIMEOUT
        });
        withdrawn.push((offer_id, Instant::now()));
    }

    /// Takes the withdrawals for `peer` that are still worth sending: after the
    /// offer window the peer's prompt has expired on its own.
    pub(crate) fn take(&self, peer: PublicKey) -> Vec<u64> {
        self.inner
            .lock()
            .unwrap()
            .remove(&peer)
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, at)| at.elapsed() < PARKED_ACCEPT_TRANSFER_TIMEOUT)
            .map(|(offer_id, _)| offer_id)
            .collect()
    }

    /// Forgets `peer`'s withdrawals, when the contact is retired.
    pub(crate) fn clear_peer(&self, peer: PublicKey) {
        self.inner.lock().unwrap().remove(&peer);
    }

    pub(crate) fn clear_all(&self) {
        self.inner.lock().unwrap().clear();
    }
}

/// How long a callee remembers an offer after first receiving it. A caller's
/// window is at most `HELLO_TIMEOUT` plus the answer margin plus the ringtone
/// extension from its first write, so no re-drive of the offer arrives later.
const INCOMING_OFFER_RETENTION: Duration = Duration::from_secs(30);

/// Offers remembered per peer. A peer has one live offer; the others are
/// earlier offers kept so a late re-drive or withdrawal still finds its record.
const INCOMING_OFFERS_PER_PEER: usize = 4;

/// What the callee knows about one of a peer's offers. The user's acceptance of it lives
/// in the call slot, with the call that answers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct IncomingOffer {
    /// When the offer's prompt expires: `HELLO_TIMEOUT` from first receipt.
    pub(crate) deadline: Instant,
    withdrawn: bool,
}

impl IncomingOffer {
    pub(crate) fn is_withdrawn(&self) -> bool {
        self.withdrawn
    }
}

#[derive(Clone, Copy)]
struct IncomingOfferRecord {
    offer_id: u64,
    received_at: Instant,
    offer: IncomingOffer,
}

/// The callee's record of each peer's offers: one deadline per offer, from the
/// first time any session of the peer received its `Hello`, kept across
/// re-drives, prompt transfers and deferred candidates.
#[derive(Clone, Default)]
pub(crate) struct IncomingOffers {
    inner: Arc<StdMutex<HashMap<PublicKey, VecDeque<IncomingOfferRecord>>>>,
}

impl IncomingOffers {
    /// Records that a `Hello` for `offer_id` arrived and returns the offer. The
    /// first receipt fixes the deadline at `HELLO_TIMEOUT` from now; a later
    /// receipt of the same offer returns that deadline unchanged.
    pub(crate) fn receive(&self, peer: PublicKey, offer_id: u64) -> IncomingOffer {
        self.upsert(peer, offer_id, |_| {})
    }

    /// Records that the caller withdrew `offer_id`.
    pub(crate) fn withdraw(&self, peer: PublicKey, offer_id: u64) {
        self.upsert(peer, offer_id, |offer| offer.withdrawn = true);
    }

    fn upsert(
        &self,
        peer: PublicKey,
        offer_id: u64,
        update: impl FnOnce(&mut IncomingOffer),
    ) -> IncomingOffer {
        let now = Instant::now();
        let mut inner = self.inner.lock().unwrap();
        let records = inner.entry(peer).or_default();
        records.retain(|record| now.duration_since(record.received_at) < INCOMING_OFFER_RETENTION);
        let index = match records
            .iter()
            .position(|record| record.offer_id == offer_id)
        {
            Some(index) => index,
            None => {
                if records.len() == INCOMING_OFFERS_PER_PEER {
                    records.pop_front();
                }
                records.push_back(IncomingOfferRecord {
                    offer_id,
                    received_at: now,
                    offer: IncomingOffer {
                        deadline: now + HELLO_TIMEOUT,
                        withdrawn: false,
                    },
                });
                records.len() - 1
            }
        };
        let record = &mut records[index];
        update(&mut record.offer);
        record.offer
    }

    /// Forgets `peer`'s offers, when the contact is retired.
    pub(crate) fn clear_peer(&self, peer: PublicKey) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use iroh::SecretKey;

    const OFFER: u64 = 0x5f3a_9c1e_d2b4_8e07;

    #[tokio::test(start_paused = true)]
    async fn an_offer_keeps_its_first_deadline_and_its_withdrawal_until_it_is_evicted() {
        let offers = IncomingOffers::default();
        let peer = SecretKey::generate().public();
        let first = offers.receive(peer, OFFER);
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_eq!(offers.receive(peer, OFFER), first);

        offers.withdraw(peer, OFFER);
        assert!(offers.receive(peer, OFFER).is_withdrawn());
        assert_eq!(offers.receive(peer, OFFER).deadline, first.deadline);

        for later in 1..=INCOMING_OFFERS_PER_PEER as u64 {
            offers.withdraw(peer, OFFER + later);
        }
        assert!(!offers.receive(peer, OFFER).is_withdrawn());
    }
}
