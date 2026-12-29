//! Decides whether the connection under a session is dead when a newer connection of the same
//! peer arrives, for example after the peer was killed and started again (MS-CALLS-25).

use std::time::Duration;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

/// How long a connection whose peer is there can go without a datagram from it. The
/// transport pings after five seconds without one, and the peer's transport answers.
const SILENCE_LIMIT: Duration = Duration::from_secs(8);

/// How a challenge by a newer connection ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Challenge {
    /// The peer was heard on this connection after the newer one had arrived, so it holds
    /// both, as after two dials that crossed.
    Answered,
    /// The peer has been silent for [`SILENCE_LIMIT`]. It has lost this connection.
    Unanswered,
}

/// What a connection hears from its peer, counted in the datagrams it has received.
#[derive(Debug)]
pub(super) struct PeerSilence {
    /// The count when it last changed, and when that was seen.
    heard: (u64, Instant),
    /// The count when a newer connection arrived that still waits for an answer.
    challenged: Option<u64>,
}

impl PeerSilence {
    pub(super) fn new(received: u64) -> Self {
        Self {
            heard: (received, Instant::now()),
            challenged: None,
        }
    }

    /// A newer connection of the peer arrived. The silence before it counts too, because a
    /// peer that was killed fell silent before it could dial again.
    pub(super) fn challenge(&mut self, received: u64) {
        self.challenged = Some(received);
    }

    /// Takes the current count and returns how a challenge ended, if it ended now.
    pub(super) fn observe(&mut self, received: u64) -> Option<Challenge> {
        if received != self.heard.0 {
            self.heard = (received, Instant::now());
        }
        let challenged = self.challenged?;
        let ended = if received != challenged {
            Challenge::Answered
        } else if self.heard.1.elapsed() >= SILENCE_LIMIT {
            Challenge::Unanswered
        } else {
            return None;
        };
        self.challenged = None;
        Some(ended)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::advance;

    const JUST_UNDER_THE_LIMIT: Duration = Duration::from_millis(7_999);

    #[tokio::test(start_paused = true)]
    async fn a_connection_nobody_challenges_may_stay_silent() {
        let mut silence = PeerSilence::new(40);
        advance(SILENCE_LIMIT * 4).await;
        assert_eq!(silence.observe(40), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_challenge_is_unanswered_once_the_peer_was_silent_for_eight_seconds() {
        let mut silence = PeerSilence::new(40);
        silence.challenge(40);
        advance(JUST_UNDER_THE_LIMIT).await;
        assert_eq!(silence.observe(40), None);

        advance(Duration::from_millis(1)).await;
        assert_eq!(silence.observe(40), Some(Challenge::Unanswered));
        assert_eq!(silence.observe(40), None, "a challenge ends once");
    }

    /// The peer was killed some time before its next run dials.
    #[tokio::test(start_paused = true)]
    async fn the_silence_before_the_challenge_counts() {
        let mut silence = PeerSilence::new(40);
        advance(Duration::from_secs(5)).await;
        assert_eq!(silence.observe(40), None);
        silence.challenge(40);

        advance(Duration::from_secs(3)).await;
        assert_eq!(silence.observe(40), Some(Challenge::Unanswered));
    }

    /// What arrived just before the challenge shows when the peer was last there, and is
    /// no answer to it.
    #[tokio::test(start_paused = true)]
    async fn a_datagram_from_before_the_challenge_restarts_the_silence_and_answers_nothing() {
        let mut silence = PeerSilence::new(40);
        advance(Duration::from_secs(5)).await;
        silence.challenge(41);
        assert_eq!(silence.observe(41), None);

        advance(JUST_UNDER_THE_LIMIT).await;
        assert_eq!(silence.observe(41), None);
        advance(Duration::from_millis(1)).await;
        assert_eq!(silence.observe(41), Some(Challenge::Unanswered));
    }

    /// After two dials that crossed, the connection that lost waits behind the other for
    /// good. A later gap in the network must not end the session then.
    #[tokio::test(start_paused = true)]
    async fn a_peer_heard_after_the_challenge_answers_it_for_good() {
        let mut silence = PeerSilence::new(40);
        silence.challenge(40);
        advance(JUST_UNDER_THE_LIMIT).await;
        assert_eq!(silence.observe(41), Some(Challenge::Answered));

        advance(SILENCE_LIMIT * 4).await;
        assert_eq!(silence.observe(41), None);
    }

    #[tokio::test(start_paused = true)]
    async fn every_newer_connection_challenges_again() {
        let mut silence = PeerSilence::new(40);
        silence.challenge(40);
        assert_eq!(silence.observe(41), Some(Challenge::Answered));

        silence.challenge(41);
        advance(SILENCE_LIMIT).await;
        assert_eq!(silence.observe(41), Some(Challenge::Unanswered));
    }
}
