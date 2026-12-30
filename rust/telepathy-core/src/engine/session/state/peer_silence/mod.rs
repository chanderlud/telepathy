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
mod tests;
