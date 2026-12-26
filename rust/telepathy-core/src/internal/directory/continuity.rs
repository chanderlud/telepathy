//! Offer continuity across a collision replacement: withdrawn offers still worth
//! delivering, the callee's record of each peer's offers and our dials still connecting.
use super::prompt_limit::PromptLimits;
use crate::internal::HELLO_TIMEOUT;
use iroh::PublicKey;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::sync::Notify;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

/// How long an accepted answer or a withdrawal stays worth delivering to a re-driven
/// offer; matches the callee's offer window.
pub(crate) const REDRIVE_WINDOW: Duration = HELLO_TIMEOUT;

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
        withdrawn.retain(|(held, at)| *held != offer_id && at.elapsed() < REDRIVE_WINDOW);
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
            .filter(|(_, at)| at.elapsed() < REDRIVE_WINDOW)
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
    declined: bool,
}

impl IncomingOffer {
    pub(crate) fn is_withdrawn(&self) -> bool {
        self.withdrawn
    }

    /// How the offer is over, if it is. `deadline` is when it expires, which can be earlier
    /// than the one in this record.
    pub(crate) fn over(&self, deadline: Instant) -> Option<OfferOver> {
        if self.withdrawn {
            Some(OfferOver::Withdrawn)
        } else if self.declined {
            Some(OfferOver::Declined)
        } else {
            (Instant::now() >= deadline).then_some(OfferOver::Expired)
        }
    }
}

/// Why a peer's offer can no longer ask the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OfferOver {
    Withdrawn,
    /// The user declined it. The caller may not know yet, because no session was there to
    /// tell it.
    Declined,
    Expired,
}

#[derive(Clone, Copy)]
struct IncomingOfferRecord {
    offer_id: u64,
    received_at: Instant,
    offer: IncomingOffer,
}

/// The callee's record of each peer's offers: one deadline per offer, from the
/// first time any session of the peer received its `Hello`, kept across
/// re-drives, prompt transfers and deferred candidates. It also decides when the peer's next
/// offer may ask the user (see [`PromptLimits`]).
#[derive(Clone, Default)]
pub(crate) struct IncomingOffers {
    limits: PromptLimits,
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

    /// Records that the user declined `offer_id`.
    pub(crate) fn declined(&self, peer: PublicKey, offer_id: u64) {
        self.upsert(peer, offer_id, |offer| offer.declined = true);
        self.limits.declined(peer, Instant::now());
    }

    /// Records that the user let an offer of `peer` expire.
    pub(crate) fn unanswered(&self, peer: PublicKey) {
        self.limits.declined(peer, Instant::now());
    }

    /// Records that the user accepted an offer of `peer` or called it, so it may prompt
    /// again at once.
    pub(crate) fn accepted(&self, peer: PublicKey) {
        self.limits.lift(peer);
    }

    /// Claims a prompt for `peer` unless the user turned it down a moment ago.
    pub(crate) fn may_prompt(&self, peer: PublicKey) -> bool {
        self.limits.open(peer, Instant::now())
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
                        declined: false,
                    },
                });
                records.len() - 1
            }
        };
        let record = &mut records[index];
        update(&mut record.offer);
        record.offer
    }

    /// Forgets `peer`'s offers and its pause, when the contact is retired.
    pub(crate) fn clear_peer(&self, peer: PublicKey) {
        self.inner.lock().unwrap().remove(&peer);
        self.limits.lift(peer);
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
