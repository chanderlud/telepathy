use super::REDRIVE_WINDOW;
use iroh::PublicKey;
use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use tokio::sync::Notify;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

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
    pub(in crate::engine::directory) fn continue_from(&self, earlier: &Self) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;
    use iroh::SecretKey;

    const OFFER: u64 = 0x5f3a_9c1e_d2b4_8e07;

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
}
