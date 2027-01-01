use super::prompt_limit::PromptLimits;
use crate::engine::HELLO_TIMEOUT;
use iroh::PublicKey;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

/// How long a callee remembers an offer. A caller waits for at most `HELLO_TIMEOUT` plus
/// the answer margin and the ringtone extension, so no re-drive arrives later.
const INCOMING_OFFER_RETENTION: Duration = Duration::from_secs(30);

/// Offers remembered per peer, so that a late re-drive or withdrawal still finds its
/// record. More than a user can place and withdraw in the time an offer is kept for.
const INCOMING_OFFERS_PER_PEER: usize = 16;

/// The callee's record of each peer's offers. An offer keeps the deadline from its first
/// `Hello` across re-drives, prompt transfers and deferred candidates.
#[derive(Clone, Default)]
pub(crate) struct IncomingOffers {
    limits: PromptLimits,
    inner: Arc<StdMutex<HashMap<PublicKey, VecDeque<IncomingOfferRecord>>>>,
}

impl IncomingOffers {
    /// Records a `Hello` for `offer_id`. The first receipt fixes the deadline at
    /// `HELLO_TIMEOUT` from now.
    pub(crate) fn receive(&self, peer: PublicKey, offer_id: u64) -> IncomingOffer {
        self.upsert(peer, offer_id, |_| {})
    }

    /// Records that the caller withdrew `offer_id`.
    pub(crate) fn withdraw(&self, peer: PublicKey, offer_id: u64) {
        self.upsert(peer, offer_id, |offer| offer.withdrawn = true);
    }

    /// Whether the caller may still be in the call of an offer it sent. Not if it withdrew the
    /// offer, and not if so many others came since that a withdrawal would be forgotten.
    pub(crate) fn still_stands(&self, peer: PublicKey, offer_id: u64) -> bool {
        self.inner
            .lock()
            .unwrap()
            .get(&peer)
            .into_iter()
            .flatten()
            .any(|record| record.offer_id == offer_id && !record.offer.withdrawn)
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

#[derive(Clone, Copy)]
struct IncomingOfferRecord {
    offer_id: u64,
    received_at: Instant,
    offer: IncomingOffer,
}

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

        let other = OFFER - 1;
        assert!(!offers.still_stands(peer, other));
        offers.receive(peer, other);
        assert!(offers.still_stands(peer, other));
        for later in 1..=INCOMING_OFFERS_PER_PEER as u64 {
            offers.withdraw(peer, OFFER + later);
        }
        // Forgotten, so whether the caller withdrew it is unknown.
        assert!(!offers.still_stands(peer, other));
        assert!(!offers.receive(peer, OFFER).is_withdrawn());
    }

    #[tokio::test(start_paused = true)]
    async fn an_offer_is_remembered_while_its_caller_can_still_send_it_again() {
        let offers = IncomingOffers::default();
        let peer = SecretKey::generate().public();
        let first = offers.receive(peer, OFFER);
        // One received now would expire later.
        tokio::time::advance(Duration::from_millis(1)).await;
        for other in 1..INCOMING_OFFERS_PER_PEER as u64 {
            offers.receive(peer, OFFER + other);
        }
        assert_eq!(offers.receive(peer, OFFER), first, "all of them are kept");

        tokio::time::advance(INCOMING_OFFER_RETENTION - Duration::from_millis(2)).await;
        assert_eq!(offers.receive(peer, OFFER), first);
        tokio::time::advance(Duration::from_millis(1)).await;
        assert_ne!(offers.receive(peer, OFFER), first, "it starts afresh");
    }

    #[tokio::test(start_paused = true)]
    async fn an_unanswered_prompt_pauses_the_peer_until_the_user_accepts_or_calls_it() {
        let offers = IncomingOffers::default();
        let peer = SecretKey::generate().public();
        assert!(offers.may_prompt(peer));
        offers.unanswered(peer);
        assert!(!offers.may_prompt(peer));
        offers.accepted(peer);
        assert!(offers.may_prompt(peer));

        let first = offers.receive(peer, OFFER);
        tokio::time::advance(Duration::from_secs(1)).await;
        offers.clear_all();
        assert_ne!(offers.receive(peer, OFFER), first);
    }
}
