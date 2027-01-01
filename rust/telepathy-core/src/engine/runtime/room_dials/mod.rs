use crate::engine::runtime::retry::exponential_backoff_ms;
use iroh::PublicKey;
use std::collections::{HashMap, HashSet};
use std::time::Duration;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

const ROOM_DIAL_CONCURRENCY: usize = 16;
/// How long a dial may keep its place among those running at once. A member that is there
/// answers sooner. Without this limit an absent one keeps the place for iroh's 30 seconds.
pub(crate) const ROOM_DIAL_TIMEOUT: Duration = Duration::from_secs(10);
const ROOM_DIAL_BACKOFF_BASE_MS: u64 = 100;
const ROOM_DIAL_BACKOFF_MAX_MS: u64 = 30_000;
const ROOM_DIAL_EXISTING_SESSION_BACKOFF: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(crate) struct RoomDialScheduler {
    dials: HashMap<PublicKey, RoomDialState>,
    rearms: HashMap<PublicKey, RoomRearmState>,
    next_attempt_id: u64,
}

impl RoomDialScheduler {
    pub(crate) fn reconcile(
        &mut self,
        desired: Option<(u64, HashSet<PublicKey>)>,
        admitted_sessions: &HashSet<PublicKey>,
        active_sessions: &HashSet<PublicKey>,
        now: Instant,
    ) {
        let Some((room_generation, desired_peers)) = desired else {
            self.cancel_all();
            return;
        };

        self.dials.retain(|peer, dial| {
            let keep = dial.room_generation == room_generation && desired_peers.contains(peer);
            if !keep {
                dial.cancel.cancel();
            }
            keep
        });
        self.rearms.retain(|peer, rearm| {
            rearm.room_generation == room_generation && desired_peers.contains(peer)
        });

        for (peer, dial) in &mut self.dials {
            let has_session = active_sessions.contains(peer);
            let has_live_session = admitted_sessions.contains(peer);
            if dial.has_session && !has_session && !dial.in_flight && dial.retries == 0 {
                dial.next_attempt_at = now + ROOM_DIAL_EXISTING_SESSION_BACKOFF;
            }
            if has_live_session && !dial.has_live_session {
                dial.in_flight = false;
                dial.retries = 0;
                self.rearms.remove(peer);
                // The worker reports when the session ends. Retire its attempt
                // now so that exit cannot charge the budget or touch a redial.
                self.next_attempt_id = self.next_attempt_id.wrapping_add(1);
                dial.attempt_id = self.next_attempt_id;
            }
            dial.has_session = has_session;
            dial.has_live_session = has_live_session;
        }

        for peer in desired_peers {
            if self.dials.contains_key(&peer) {
                continue;
            }
            self.next_attempt_id = self.next_attempt_id.wrapping_add(1);
            let has_session = active_sessions.contains(&peer);
            let has_live_session = admitted_sessions.contains(&peer);
            self.dials.insert(
                peer,
                RoomDialState {
                    room_generation,
                    attempt_id: self.next_attempt_id,
                    retries: 0,
                    next_attempt_at: now,
                    in_flight: false,
                    has_session,
                    has_live_session,
                    cancel: CancellationToken::new(),
                },
            );
        }
    }

    pub(crate) fn take_ready(
        &mut self,
        now: Instant,
        has_direct_dial: impl Fn(&PublicKey) -> bool,
    ) -> Vec<RoomDialLaunch> {
        let available = ROOM_DIAL_CONCURRENCY.saturating_sub(
            self.dials
                .values()
                .filter(|dial| dial.in_flight && !dial.has_session && !dial.has_live_session)
                .count(),
        );
        if available == 0 {
            return Vec::new();
        }

        let mut ready: Vec<_> = self
            .dials
            .iter_mut()
            .filter(|(_, dial)| {
                !dial.in_flight
                    && !dial.has_session
                    && !dial.has_live_session
                    && dial.next_attempt_at <= now
            })
            .filter(|(peer, _)| !has_direct_dial(peer))
            .collect();
        // The one that has waited longest goes first. Otherwise a few unreachable members
        // of a large room could take every free place again and again.
        ready.sort_unstable_by_key(|(_, dial)| dial.next_attempt_at);
        ready
            .into_iter()
            .take(available)
            .map(|(peer, dial)| {
                dial.in_flight = true;
                RoomDialLaunch {
                    peer: *peer,
                    room_generation: dial.room_generation,
                    attempt_id: dial.attempt_id,
                    cancel: dial.cancel.clone(),
                }
            })
            .collect()
    }

    pub(crate) fn complete(&mut self, event: RoomDialEvent, now: Instant) {
        let Some(dial) = self.dials.get_mut(&event.peer) else {
            return;
        };
        if dial.room_generation != event.room_generation || dial.attempt_id != event.attempt_id {
            return;
        }

        dial.in_flight = false;
        dial.retries = dial.retries.saturating_add(1);
        dial.next_attempt_at = now + room_dial_backoff(dial.retries);
    }

    pub(crate) fn is_in_flight(&self, peer: PublicKey) -> bool {
        self.dials.get(&peer).is_some_and(|dial| dial.in_flight)
    }

    /// Whether to notify a retained member that is not admitted to re-arm its session.
    /// The first time in a room generation is immediate. Later ones follow the room dial
    /// backoff, so that a departed member is not re-negotiated on every reconcile tick.
    pub(crate) fn rearm(&mut self, peer: PublicKey, room_generation: u64, now: Instant) -> bool {
        let attempts = match self.rearms.get(&peer) {
            Some(rearm) if rearm.room_generation == room_generation => {
                if now < rearm.last_attempt_at + room_dial_backoff(rearm.attempts) {
                    return false;
                }
                rearm.attempts.saturating_add(1)
            }
            _ => 1,
        };
        self.rearms.insert(
            peer,
            RoomRearmState {
                room_generation,
                attempts,
                last_attempt_at: now,
            },
        );
        true
    }

    pub(crate) fn cancel_all(&mut self) {
        for dial in self.dials.values() {
            dial.cancel.cancel();
        }
        self.dials.clear();
        self.rearms.clear();
    }
}

struct RoomDialState {
    room_generation: u64,
    attempt_id: u64,
    retries: u32,
    next_attempt_at: Instant,
    in_flight: bool,
    has_session: bool,
    has_live_session: bool,
    cancel: CancellationToken,
}

pub(crate) struct RoomDialLaunch {
    pub(crate) peer: PublicKey,
    pub(crate) room_generation: u64,
    pub(crate) attempt_id: u64,
    pub(crate) cancel: CancellationToken,
}

struct RoomRearmState {
    room_generation: u64,
    attempts: u32,
    last_attempt_at: Instant,
}

pub(crate) struct RoomDialEvent {
    pub(crate) peer: PublicKey,
    pub(crate) room_generation: u64,
    pub(crate) attempt_id: u64,
}

fn room_dial_backoff(retries: u32) -> Duration {
    Duration::from_millis(exponential_backoff_ms(
        ROOM_DIAL_BACKOFF_BASE_MS,
        ROOM_DIAL_BACKOFF_MAX_MS,
        // The first attempt already waits the base delay.
        retries.max(1),
    ))
}

#[cfg(test)]
mod tests;
