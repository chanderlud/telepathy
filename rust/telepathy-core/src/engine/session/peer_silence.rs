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

/// How far into its silence a connection's ping has left. The counts are taken once a
/// second, and six seconds between two of them are the first gap longer than five.
const PING_SENT: Duration = Duration::from_millis(5_500);

/// How a challenge by a newer connection ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Challenge {
    /// The peer was heard on this connection after the newer one had arrived, so it holds
    /// both, as after two dials that crossed.
    Answered,
    /// The peer has been silent here for [`SILENCE_LIMIT`], and was heard on the newer
    /// connection after this one's ping had left. It has lost this connection.
    Unanswered,
}

/// What a connection hears from its peer, counted in the datagrams it has received.
#[derive(Debug)]
pub(super) struct PeerSilence {
    /// The count when it last changed.
    received: u64,
    /// When that was seen, or when the peer came back after it had been away since.
    silent_since: Instant,
    /// The count when a newer connection arrived that still waits for an answer.
    challenged: Option<u64>,
    /// The count of that newer connection when it last changed, and when that was seen.
    newer_heard: (u64, Instant),
}

impl PeerSilence {
    pub(super) fn new(received: u64) -> Self {
        let now = Instant::now();
        Self {
            received,
            silent_since: now,
            challenged: None,
            newer_heard: (0, now),
        }
    }

    /// A newer connection of the peer arrived, on which it was heard just now. The silence
    /// before it counts too, because a peer that was killed fell silent before it could
    /// dial again.
    pub(super) fn challenge(&mut self, received: u64, newer_received: u64) {
        self.challenged = Some(received);
        self.newer_heard = (newer_received, Instant::now());
    }

    /// Takes the current count, and that of the newer connection while it is there, and
    /// returns how a challenge ended, if it ended now.
    pub(super) fn observe(
        &mut self,
        received: u64,
        newer_received: Option<u64>,
    ) -> Option<Challenge> {
        let now = Instant::now();
        if received != self.received {
            (self.received, self.silent_since) = (received, now);
        }
        let challenged = self.challenged?;
        if received != challenged {
            self.challenged = None;
            return Some(Challenge::Answered);
        }
        if let Some(newer_received) = newer_received
            && newer_received != self.newer_heard.0
        {
            // The peer was away from both connections, as when its device sleeps. This
            // connection gets its time to answer again.
            if now.duration_since(self.newer_heard.1) >= SILENCE_LIMIT {
                self.silent_since = now;
            }
            self.newer_heard = (newer_received, now);
        }
        // A peer that was heard nowhere since the ping left may only be away.
        let ignored_the_ping = self.newer_heard.1 >= self.silent_since + PING_SENT;
        if !ignored_the_ping || now.duration_since(self.silent_since) < SILENCE_LIMIT {
            return None;
        }
        self.challenged = None;
        Some(Challenge::Unanswered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::advance;

    const JUST_UNDER_THE_LIMIT: Duration = Duration::from_millis(7_999);
    const ONCE_THE_PING_LEFT: Duration = Duration::from_millis(5_500);
    const THE_REST_OF_THE_LIMIT: Duration = Duration::from_millis(2_500);

    #[tokio::test(start_paused = true)]
    async fn a_connection_nobody_challenges_may_stay_silent() {
        let mut silence = PeerSilence::new(40);
        advance(SILENCE_LIMIT * 4).await;
        assert_eq!(silence.observe(40, Some(7)), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_challenge_is_unanswered_once_the_peer_was_silent_for_eight_seconds() {
        let mut silence = PeerSilence::new(40);
        silence.challenge(40, 10);
        advance(JUST_UNDER_THE_LIMIT).await;
        assert_eq!(silence.observe(40, Some(11)), None);

        advance(Duration::from_millis(1)).await;
        assert_eq!(silence.observe(40, Some(11)), Some(Challenge::Unanswered));
        assert_eq!(silence.observe(40, Some(12)), None, "a challenge ends once");
    }

    /// A device that sleeps, or a network that is down, silences both connections.
    #[tokio::test(start_paused = true)]
    async fn a_peer_that_is_silent_on_both_connections_is_not_given_up() {
        let mut silence = PeerSilence::new(40);
        silence.challenge(40, 10);
        for _ in 0..32 {
            advance(Duration::from_secs(1)).await;
            assert_eq!(silence.observe(40, Some(10)), None);
        }
    }

    /// Before the ping left, a peer that is heard elsewhere has not ignored it.
    #[tokio::test(start_paused = true)]
    async fn a_peer_heard_on_the_newer_connection_before_the_ping_left_is_not_given_up() {
        let mut silence = PeerSilence::new(40);
        silence.challenge(40, 10);
        advance(Duration::from_millis(5_499)).await;
        assert_eq!(silence.observe(40, Some(11)), None);

        advance(SILENCE_LIMIT * 4).await;
        assert_eq!(silence.observe(40, Some(11)), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_heard_on_the_newer_connection_once_the_ping_left_has_ignored_it() {
        let mut silence = PeerSilence::new(40);
        silence.challenge(40, 10);
        advance(ONCE_THE_PING_LEFT).await;
        assert_eq!(silence.observe(40, Some(11)), None);

        advance(THE_REST_OF_THE_LIMIT).await;
        assert_eq!(silence.observe(40, Some(11)), Some(Challenge::Unanswered));
    }

    /// The next run of a peer that was killed connects before the ping of the dead
    /// connection leaves. Its own ping is answered later, and shows that the peer is there.
    #[tokio::test(start_paused = true)]
    async fn a_silent_connection_is_given_up_when_the_newer_one_is_heard_again() {
        let mut silence = PeerSilence::new(40);
        advance(Duration::from_secs(5)).await;
        silence.challenge(40, 10);
        advance(Duration::from_secs(4)).await;
        assert_eq!(silence.observe(40, Some(10)), None);

        advance(Duration::from_secs(1)).await;
        assert_eq!(silence.observe(40, Some(11)), Some(Challenge::Unanswered));
    }

    /// The peer was killed some time before its next run dials.
    #[tokio::test(start_paused = true)]
    async fn the_silence_before_the_challenge_counts() {
        let mut silence = PeerSilence::new(40);
        advance(ONCE_THE_PING_LEFT).await;
        assert_eq!(silence.observe(40, None), None);
        silence.challenge(40, 10);

        advance(THE_REST_OF_THE_LIMIT).await;
        assert_eq!(silence.observe(40, Some(10)), Some(Challenge::Unanswered));
    }

    /// What arrived just before the challenge shows when the peer was last there, and is
    /// no answer to it.
    #[tokio::test(start_paused = true)]
    async fn a_datagram_from_before_the_challenge_restarts_the_silence_and_answers_nothing() {
        let mut silence = PeerSilence::new(40);
        advance(Duration::from_secs(5)).await;
        silence.challenge(41, 10);
        assert_eq!(silence.observe(41, Some(10)), None);

        advance(JUST_UNDER_THE_LIMIT).await;
        assert_eq!(silence.observe(41, Some(11)), None);
        advance(Duration::from_millis(1)).await;
        assert_eq!(silence.observe(41, Some(11)), Some(Challenge::Unanswered));
    }

    /// After two dials that crossed, the connection that lost waits behind the other for
    /// good. A later gap in the network must not end the session then.
    #[tokio::test(start_paused = true)]
    async fn a_peer_heard_after_the_challenge_answers_it_for_good() {
        let mut silence = PeerSilence::new(40);
        silence.challenge(40, 10);
        advance(JUST_UNDER_THE_LIMIT).await;
        assert_eq!(silence.observe(41, Some(11)), Some(Challenge::Answered));

        advance(SILENCE_LIMIT * 4).await;
        assert_eq!(silence.observe(41, Some(12)), None);
    }

    #[tokio::test(start_paused = true)]
    async fn every_newer_connection_challenges_again() {
        let mut silence = PeerSilence::new(40);
        silence.challenge(40, 10);
        assert_eq!(silence.observe(41, Some(10)), Some(Challenge::Answered));

        silence.challenge(41, 3);
        advance(ONCE_THE_PING_LEFT).await;
        assert_eq!(silence.observe(41, Some(4)), None);
        advance(THE_REST_OF_THE_LIMIT).await;
        assert_eq!(silence.observe(41, Some(4)), Some(Challenge::Unanswered));
    }

    /// The peer was away, and its answer on this connection may arrive after the one on
    /// the newer connection.
    #[tokio::test(start_paused = true)]
    async fn a_peer_that_comes_back_on_the_newer_connection_first_can_still_answer() {
        let mut silence = PeerSilence::new(40);
        silence.challenge(40, 10);
        advance(SILENCE_LIMIT).await;
        assert_eq!(silence.observe(40, Some(11)), None);

        advance(JUST_UNDER_THE_LIMIT).await;
        assert_eq!(silence.observe(41, Some(12)), Some(Challenge::Answered));
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_that_comes_back_on_the_newer_connection_only_is_given_up_after_the_limit() {
        let mut silence = PeerSilence::new(40);
        silence.challenge(40, 10);
        advance(SILENCE_LIMIT).await;
        assert_eq!(silence.observe(40, Some(11)), None);

        advance(JUST_UNDER_THE_LIMIT).await;
        assert_eq!(silence.observe(40, Some(12)), None);
        advance(Duration::from_millis(1)).await;
        assert_eq!(silence.observe(40, Some(12)), Some(Challenge::Unanswered));
    }

    /// A count that can no longer be read says nothing about the peer.
    #[tokio::test(start_paused = true)]
    async fn a_newer_connection_that_is_gone_is_not_heard() {
        let mut silence = PeerSilence::new(40);
        silence.challenge(40, 10);
        advance(SILENCE_LIMIT).await;
        assert_eq!(silence.observe(40, None), None);
    }
}
