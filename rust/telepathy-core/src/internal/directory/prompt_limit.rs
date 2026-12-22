//! How often one peer may ask the user to answer a call.
use crate::internal::runtime::retry::exponential_backoff_ms;
use iroh::PublicKey;
use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

/// The pause after the user declines a peer or leaves its call unanswered.
const FIRST_PAUSE_MS: u64 = 2_000;
const LONGEST_PAUSE_MS: u64 = 60_000;

/// Prompts in a row that a caller may give up on before those pause it too. Hanging
/// up and calling straight back is ordinary; doing it at wire speed is not.
const FREE_ABANDONED_PROMPTS: u32 = 3;

/// A peer that stayed quiet this long after its pause starts over.
const FORGET_AFTER: Duration = Duration::from_millis(LONGEST_PAUSE_MS);

struct Limit {
    /// Prompts since the last accepted call that the user declined or left
    /// unanswered.
    declined: u32,
    /// Prompts since then that ended some other way, or are still open.
    abandoned: u32,
    paused_until: Instant,
}

impl Limit {
    fn new(now: Instant) -> Self {
        Self {
            declined: 0,
            abandoned: 0,
            paused_until: now,
        }
    }

    fn pause_from(&mut self, now: Instant) {
        let counted = self
            .declined
            .saturating_add(self.abandoned.saturating_sub(FREE_ABANDONED_PROMPTS - 1));
        self.paused_until = now
            + Duration::from_millis(exponential_backoff_ms(
                FIRST_PAUSE_MS,
                LONGEST_PAUSE_MS,
                counted,
            ));
    }
}

/// Pauses a peer's accept prompts after ones the user did not accept, so a contact
/// cannot keep the screen busy by calling again as soon as it is declined.
#[derive(Clone, Default)]
pub(crate) struct PromptLimits {
    peers: Arc<StdMutex<HashMap<PublicKey, Limit>>>,
}

impl PromptLimits {
    /// Claims a prompt for `peer`, or refuses while the peer is paused.
    pub(super) fn open(&self, peer: PublicKey, now: Instant) -> bool {
        let mut peers = self.peers.lock().unwrap();
        let limit = peers.entry(peer).or_insert_with(|| Limit::new(now));
        if now < limit.paused_until {
            return false;
        }
        if now >= limit.paused_until + FORGET_AFTER {
            *limit = Limit::new(now);
        }
        limit.abandoned = limit.abandoned.saturating_add(1);
        limit.pause_from(now);
        true
    }

    /// Records that the user declined the prompt `peer` opened last, or let it
    /// expire.
    pub(super) fn declined(&self, peer: PublicKey, now: Instant) {
        if let Some(limit) = self.peers.lock().unwrap().get_mut(&peer) {
            limit.abandoned = limit.abandoned.saturating_sub(1);
            limit.declined = limit.declined.saturating_add(1);
            limit.pause_from(now);
        }
    }

    /// Lifts the pause, because the user accepted a call from `peer` or called it.
    pub(super) fn lift(&self, peer: PublicKey) {
        self.peers.lock().unwrap().remove(&peer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh::SecretKey;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn each_decline_pauses_the_peer_for_longer() {
        let limits = PromptLimits::default();
        let peer = SecretKey::generate().public();
        let mut now = Instant::now();
        for pause in [2, 4, 8, 16, 32, 60, 60] {
            assert!(limits.open(peer, now));
            now += 5 * SECOND;
            limits.declined(peer, now);
            let resumes = now + pause * SECOND;
            assert!(!limits.open(peer, resumes - Duration::from_millis(1)));
            now = resumes;
        }
    }

    #[test]
    fn a_refused_offer_does_not_lengthen_the_pause() {
        let limits = PromptLimits::default();
        let peer = SecretKey::generate().public();
        let now = Instant::now();
        assert!(limits.open(peer, now));
        limits.declined(peer, now);
        for _ in 0..100 {
            assert!(!limits.open(peer, now + SECOND));
        }
        assert!(limits.open(peer, now + 2 * SECOND));
    }

    #[test]
    fn a_caller_that_keeps_giving_up_is_paused_after_a_few_prompts() {
        let limits = PromptLimits::default();
        let peer = SecretKey::generate().public();
        let now = Instant::now();
        let opened = (0..100).filter(|_| limits.open(peer, now)).count();
        assert_eq!(opened, FREE_ABANDONED_PROMPTS as usize);
        assert!(!limits.open(peer, now + SECOND));
        assert!(limits.open(peer, now + 2 * SECOND));
        assert!(
            !limits.open(peer, now + 5 * SECOND),
            "the pause keeps growing"
        );
    }

    #[test]
    fn a_lifted_pause_or_a_long_silence_starts_over_and_peers_are_independent() {
        let limits = PromptLimits::default();
        let peer = SecretKey::generate().public();
        let other = SecretKey::generate().public();
        let now = Instant::now();
        for declined in [peer, other] {
            assert!(limits.open(declined, now));
            limits.declined(declined, now);
        }

        limits.lift(peer);
        assert!(limits.open(peer, now), "accepting ends the pause");
        assert!(!limits.open(other, now), "another peer stays paused");

        let later = now + 2 * SECOND + FORGET_AFTER;
        assert!(limits.open(other, later));
        limits.declined(other, later);
        assert!(
            limits.open(other, later + 2 * SECOND),
            "the pause is short again"
        );
    }
}
