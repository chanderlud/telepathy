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

/// What the callee knows about one of a peer's offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct IncomingOffer {
    /// When the offer's prompt expires: `HELLO_TIMEOUT` from first receipt.
    pub(crate) deadline: Instant,
    state: OfferState,
}

/// Where an offer stands. The user's acceptance lives here, so whatever
/// supersedes or forgets the offer also forgets the acceptance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OfferState {
    /// Nobody answered the offer yet, or the call it started has ended.
    Open,
    /// The user accepted the offer, on `session` or on one it replaced.
    Accepted { at: Instant, session: Uuid },
    /// The caller withdrew the offer.
    Withdrawn,
}

impl IncomingOffer {
    pub(crate) fn is_withdrawn(&self) -> bool {
        self.state == OfferState::Withdrawn
    }

    /// Whether the user accepted the offer recently enough for the caller to
    /// still re-drive it.
    pub(crate) fn is_accepted(&self) -> bool {
        matches!(
            self.state,
            OfferState::Accepted { at, .. } if at.elapsed() < PARKED_ACCEPT_TRANSFER_TIMEOUT
        )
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
        self.upsert(peer, offer_id, |offer| offer.state = OfferState::Withdrawn);
    }

    /// Records that the user accepted `offer_id` on `session`. A withdrawal that
    /// arrived first stands.
    pub(crate) fn accept(&self, peer: PublicKey, offer_id: u64, session: Uuid) {
        self.upsert(peer, offer_id, |offer| {
            if !offer.is_withdrawn() {
                offer.state = OfferState::Accepted {
                    at: Instant::now(),
                    session,
                };
            }
        });
    }

    /// Carries the user's acceptance of `offer_id` over to `session`, on which the
    /// caller re-drove it after a collision replaced the session it was accepted
    /// on. Returns whether there was one. The acceptance keeps its original time,
    /// so carrying it over never extends it, and one session cannot use it twice.
    pub(crate) fn carry_acceptance(&self, peer: PublicKey, offer_id: u64, session: Uuid) -> bool {
        if !self.can_carry_acceptance(peer, offer_id, session) {
            return false;
        }
        self.upsert(peer, offer_id, |offer| {
            if let OfferState::Accepted { session: held, .. } = &mut offer.state {
                *held = session;
            }
        });
        true
    }

    /// Whether `session` may answer `offer_id` with the acceptance the user gave on
    /// another session.
    pub(crate) fn can_carry_acceptance(
        &self,
        peer: PublicKey,
        offer_id: u64,
        session: Uuid,
    ) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.get(&peer).into_iter().flatten().any(|record| {
            record.offer_id == offer_id
                && record.offer.is_accepted()
                && !matches!(
                    record.offer.state,
                    OfferState::Accepted { session: held, .. } if held == session
                )
        })
    }

    /// Whether a session other than `session` answers `offer_id` with the user's
    /// acceptance now.
    pub(crate) fn is_accepted_elsewhere(
        &self,
        peer: PublicKey,
        offer_id: u64,
        session: Uuid,
    ) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.get(&peer).into_iter().flatten().any(|record| {
            record.offer_id == offer_id
                && matches!(
                    record.offer.state,
                    OfferState::Accepted { session: held, .. } if held != session
                )
        })
    }

    /// When the user's acceptance of `offer_id` expires, if `session` was the last to
    /// use it and it has not expired yet.
    pub(crate) fn acceptance_expiry(
        &self,
        peer: PublicKey,
        offer_id: u64,
        session: Uuid,
    ) -> Option<Instant> {
        let inner = self.inner.lock().unwrap();
        let record = inner
            .get(&peer)?
            .iter()
            .find(|record| record.offer_id == offer_id)?;
        match record.offer.state {
            OfferState::Accepted { at, session: held }
                if held == session && record.offer.is_accepted() =>
            {
                Some(at + PARKED_ACCEPT_TRANSFER_TIMEOUT)
            }
            _ => None,
        }
    }

    /// Ends the acceptance of `offer_id` with the call or negotiation it was given
    /// for. The caller sending the offer again asks the user again.
    pub(crate) fn retire_acceptance(&self, peer: PublicKey, offer_id: u64) {
        let mut inner = self.inner.lock().unwrap();
        for record in inner.entry(peer).or_default() {
            if record.offer_id == offer_id
                && matches!(record.offer.state, OfferState::Accepted { .. })
            {
                record.offer.state = OfferState::Open;
            }
        }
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
                        state: OfferState::Open,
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

    fn session() -> Uuid {
        Uuid::new_v4()
    }

    #[test]
    fn an_acceptance_carries_over_to_each_replacement_once() {
        let offers = IncomingOffers::default();
        let peer = SecretKey::generate().public();
        let (accepted_on, replacement, next) = (session(), session(), session());
        offers.receive(peer, OFFER);
        offers.accept(peer, OFFER, accepted_on);

        assert!(
            !offers.carry_acceptance(peer, OFFER, accepted_on),
            "the session the user accepted on has already used the acceptance"
        );
        assert!(offers.carry_acceptance(peer, OFFER, replacement));
        assert!(
            !offers.carry_acceptance(peer, OFFER, replacement),
            "a replay on the replacement must ask the user"
        );
        assert!(offers.carry_acceptance(peer, OFFER, next));
        assert!(!offers.carry_acceptance(peer, OFFER + 1, session()));
    }

    #[test]
    fn a_retired_acceptance_asks_again_and_keeps_the_first_deadline() {
        let offers = IncomingOffers::default();
        let peer = SecretKey::generate().public();
        let first = offers.receive(peer, OFFER);
        offers.accept(peer, OFFER, session());

        offers.retire_acceptance(peer, OFFER);

        assert!(!offers.carry_acceptance(peer, OFFER, session()));
        assert_eq!(offers.receive(peer, OFFER), first);
    }

    #[test]
    fn a_withdrawal_revokes_the_acceptance_and_a_late_accept_cannot_restore_it() {
        let offers = IncomingOffers::default();
        let peer = SecretKey::generate().public();
        offers.receive(peer, OFFER);
        offers.accept(peer, OFFER, session());

        offers.withdraw(peer, OFFER);
        offers.accept(peer, OFFER, session());
        offers.retire_acceptance(peer, OFFER);

        assert!(offers.receive(peer, OFFER).is_withdrawn());
        assert!(!offers.carry_acceptance(peer, OFFER, session()));
    }

    #[test]
    fn evicting_an_offer_forgets_its_acceptance() {
        let offers = IncomingOffers::default();
        let peer = SecretKey::generate().public();
        offers.receive(peer, OFFER);
        offers.accept(peer, OFFER, session());

        for later in 1..=INCOMING_OFFERS_PER_PEER as u64 {
            offers.withdraw(peer, OFFER + later);
        }

        assert!(!offers.carry_acceptance(peer, OFFER, session()));
        assert!(!offers.receive(peer, OFFER).is_accepted());
    }

    #[tokio::test(start_paused = true)]
    async fn an_acceptance_expires_from_the_first_answer_however_often_it_is_carried() {
        let offers = IncomingOffers::default();
        let peer = SecretKey::generate().public();
        offers.receive(peer, OFFER);
        offers.accept(peer, OFFER, session());

        tokio::time::advance(PARKED_ACCEPT_TRANSFER_TIMEOUT / 2).await;
        assert!(offers.carry_acceptance(peer, OFFER, session()));
        tokio::time::advance(PARKED_ACCEPT_TRANSFER_TIMEOUT / 2).await;

        assert!(!offers.carry_acceptance(peer, OFFER, session()));
    }
}
