//! Offer continuity across a collision replacement: withdrawn offers still worth
//! delivering, the callee's record of each peer's offers and our dials still connecting.
use super::prompt_limit::PromptLimits;
use crate::internal::HELLO_TIMEOUT;
use iroh::PublicKey;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::sync::{Notify, oneshot};
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

/// How long an accepted answer or a withdrawal stays worth delivering to a re-driven
/// offer; matches the callee's offer window.
pub(crate) const REDRIVE_WINDOW: Duration = HELLO_TIMEOUT;

/// How long a callee remembers an offer. A caller waits for at most `HELLO_TIMEOUT` plus
/// the answer margin and the ringtone extension, so no re-drive arrives later.
const INCOMING_OFFER_RETENTION: Duration = Duration::from_secs(30);

/// Offers remembered per peer, so that a late re-drive or withdrawal still finds its
/// record. More than a user can place and withdraw in the time an offer is kept for.
const INCOMING_OFFERS_PER_PEER: usize = 16;

/// Offers the user hung up on, per peer. A session cannot tell whether the peer read what
/// it sent before its connection failed. So every session of the peer sends each
/// `Withdraw` once, for as long as the peer's prompt can still be open.
#[derive(Clone, Default)]
pub(crate) struct WithdrawnOffers {
    inner: Arc<StdMutex<HashMap<PublicKey, Vec<Withdrawal>>>>,
    recorded: Arc<Notify>,
}

impl WithdrawnOffers {
    pub(crate) fn record(&self, peer: PublicKey, offer_id: u64) {
        let mut inner = self.inner.lock().unwrap();
        let withdrawn = inner.entry(peer).or_default();
        withdrawn.retain(|held| held.offer_id != offer_id && held.at.elapsed() < REDRIVE_WINDOW);
        withdrawn.push(Withdrawal {
            offer_id,
            at: Instant::now(),
            sent_on: Vec::new(),
        });
        drop(inner);
        self.recorded.notify_waiters();
    }

    /// The withdrawals `session` has not sent to `peer` yet. It has to send them now.
    pub(crate) fn take_unsent(&self, peer: PublicKey, session: Uuid) -> Vec<u64> {
        let mut inner = self.inner.lock().unwrap();
        let Some(withdrawn) = inner.get_mut(&peer) else {
            return Vec::new();
        };
        withdrawn.retain(|held| held.at.elapsed() < REDRIVE_WINDOW);
        let mut unsent = Vec::new();
        for held in withdrawn {
            if !held.sent_on.contains(&session) {
                held.sent_on.push(session);
                unsent.push(held.offer_id);
            }
        }
        unsent
    }

    /// Resolves with [`Self::take_unsent`] once there is any. Dropping the future loses none.
    pub(crate) async fn next_unsent(&self, peer: PublicKey, session: Uuid) -> Vec<u64> {
        loop {
            let recorded = self.recorded.notified();
            tokio::pin!(recorded);
            recorded.as_mut().enable();
            let unsent = self.take_unsent(peer, session);
            if !unsent.is_empty() {
                return unsent;
            }
            recorded.await;
        }
    }

    /// `session` told `peer` in another way that the user left the call of `offer_id`.
    pub(crate) fn mark_sent(&self, peer: PublicKey, offer_id: u64, session: Uuid) {
        let mut inner = self.inner.lock().unwrap();
        for held in inner.get_mut(&peer).into_iter().flatten() {
            if held.offer_id == offer_id && !held.sent_on.contains(&session) {
                held.sent_on.push(session);
            }
        }
    }

    /// Forgets `peer`'s withdrawals, when the contact is retired.
    pub(crate) fn clear_peer(&self, peer: PublicKey) {
        self.inner.lock().unwrap().remove(&peer);
    }

    /// Takes over what the sessions of `earlier` may not have delivered.
    pub(super) fn continue_from(&self, earlier: &Self) {
        let earlier = std::mem::take(&mut *earlier.inner.lock().unwrap());
        self.inner.lock().unwrap().extend(earlier);
    }
}

struct Withdrawal {
    offer_id: u64,
    at: Instant,
    /// The sessions that told the peer.
    sent_on: Vec<Uuid>,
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

#[derive(Clone, Copy)]
struct IncomingOfferRecord {
    offer_id: u64,
    received_at: Instant,
    offer: IncomingOffer,
}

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

/// Our outbound direct dials that are still connecting, per peer.
#[derive(Clone, Default)]
pub(crate) struct InFlightDials {
    inner: Arc<(StdMutex<HashMap<PublicKey, usize>>, Notify)>,
}

impl InFlightDials {
    pub(super) fn begin(&self, peer: PublicKey, attempt: oneshot::Sender<()>) -> InFlightDial {
        *self.inner.0.lock().unwrap().entry(peer).or_default() += 1;
        InFlightDial {
            dials: self.clone(),
            peer,
            _attempt: attempt,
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

/// Marks one outbound dial as connecting until dropped.
pub(crate) struct InFlightDial {
    dials: InFlightDials,
    peer: PublicKey,
    /// The directory ends the dial's attempt when this drops.
    _attempt: oneshot::Sender<()>,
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
    use futures_util::FutureExt;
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

    /// Every session sends a withdrawal once, until the peer's prompt has expired. One that
    /// waits hears of it.
    #[tokio::test(start_paused = true)]
    async fn every_session_sends_a_withdrawal_once() {
        let withdrawn = WithdrawnOffers::default();
        let peer = SecretKey::generate().public();
        let other_peer = SecretKey::generate().public();
        let (carried, replacement) = (Uuid::new_v4(), Uuid::new_v4());
        let mut waiting = std::pin::pin!(withdrawn.next_unsent(peer, replacement));
        assert!(waiting.as_mut().now_or_never().is_none());

        withdrawn.record(peer, OFFER);
        withdrawn.mark_sent(peer, OFFER, carried);

        assert_eq!(waiting.await, [OFFER]);
        assert!(withdrawn.take_unsent(other_peer, carried).is_empty());
        for third_or_later in [Uuid::new_v4(), Uuid::new_v4()] {
            assert_eq!(withdrawn.take_unsent(peer, third_or_later), [OFFER]);
            for told in [carried, replacement, third_or_later] {
                assert!(withdrawn.take_unsent(peer, told).is_empty());
            }
        }

        // The manager restarts.
        let after_restart = WithdrawnOffers::default();
        after_restart.continue_from(&withdrawn);
        assert!(withdrawn.take_unsent(peer, Uuid::new_v4()).is_empty());
        assert_eq!(after_restart.take_unsent(peer, Uuid::new_v4()), [OFFER]);
        assert!(after_restart.take_unsent(peer, carried).is_empty());
        let withdrawn = after_restart;

        tokio::time::advance(REDRIVE_WINDOW).await;
        assert!(withdrawn.take_unsent(peer, Uuid::new_v4()).is_empty());
    }

    #[test]
    fn a_withdrawal_leaves_those_of_other_offers_and_peers_alone() {
        let withdrawn = WithdrawnOffers::default();
        let [peer, other_peer] = [(); 2].map(|()| SecretKey::generate().public());
        let later = OFFER + 1;
        withdrawn.record(peer, OFFER);
        withdrawn.record(peer, later);
        withdrawn.record(other_peer, OFFER);
        assert_eq!(withdrawn.take_unsent(peer, Uuid::new_v4()), [OFFER, later]);

        let told = Uuid::new_v4();
        withdrawn.mark_sent(peer, OFFER, told);
        assert_eq!(withdrawn.take_unsent(peer, told), [later]);

        withdrawn.record(peer, OFFER);
        assert_eq!(
            withdrawn.take_unsent(peer, Uuid::new_v4()),
            [later, OFFER],
            "a repeated hang-up is sent once"
        );

        withdrawn.clear_peer(peer);
        assert!(withdrawn.take_unsent(peer, Uuid::new_v4()).is_empty());
        assert_eq!(withdrawn.take_unsent(other_peer, Uuid::new_v4()), [OFFER]);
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

    #[test]
    fn a_peer_is_being_dialed_until_its_last_dial_lands() {
        let dials = InFlightDials::default();
        let [peer, other_peer] = [(); 2].map(|()| SecretKey::generate().public());
        assert!(!dials.in_flight(peer));
        let first = dials.begin(peer, oneshot::channel().0);
        let second = dials.begin(peer, oneshot::channel().0);
        assert!(dials.in_flight(peer) && !dials.in_flight(other_peer));
        let mut landed = std::pin::pin!(dials.wait_landed(peer));
        assert!(landed.as_mut().now_or_never().is_none());

        drop(first);
        assert!(dials.in_flight(peer));
        assert!(landed.as_mut().now_or_never().is_none());
        drop(second);

        assert!(!dials.in_flight(peer));
        assert!(landed.now_or_never().is_some());
        assert!(dials.wait_landed(other_peer).now_or_never().is_some());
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
