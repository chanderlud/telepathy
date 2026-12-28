use crate::internal::runtime::retry::exponential_backoff_ms;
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
mod tests {
    use super::*;
    use crate::internal::room::MAX_ROOM_MEMBERS;
    use iroh::SecretKey;

    const LONGEST_BACKOFF: Duration = Duration::from_millis(ROOM_DIAL_BACKOFF_MAX_MS);

    #[test]
    fn room_dial_in_flight_state_is_peer_scoped() {
        let peer = SecretKey::generate().public();
        let other = SecretKey::generate().public();
        let mut scheduler = RoomDialScheduler::default();
        scheduler.dials.insert(
            peer,
            RoomDialState {
                room_generation: 1,
                attempt_id: 1,
                retries: 0,
                next_attempt_at: Instant::now(),
                in_flight: true,
                has_session: false,
                has_live_session: false,
                cancel: CancellationToken::new(),
            },
        );

        assert!(scheduler.is_in_flight(peer));
        assert!(!scheduler.is_in_flight(other));
    }

    fn peers(count: usize) -> Vec<PublicKey> {
        (0..count).map(|_| SecretKey::generate().public()).collect()
    }

    #[test]
    fn caps_and_coalesces_ready_room_dials() {
        let peers = peers(ROOM_DIAL_CONCURRENCY + 2);
        let desired = peers.iter().copied().collect();
        let mut scheduler = RoomDialScheduler::default();
        let now = Instant::now();

        scheduler.reconcile(Some((1, desired)), &HashSet::new(), &HashSet::new(), now);
        let first = scheduler.take_ready(now, |_| false);

        assert_eq!(first.len(), ROOM_DIAL_CONCURRENCY);
        assert!(scheduler.take_ready(now, |_| false).is_empty());
        assert_eq!(
            first
                .iter()
                .map(|launch| launch.peer)
                .collect::<HashSet<_>>()
                .len(),
            ROOM_DIAL_CONCURRENCY
        );
    }

    #[test]
    fn ignores_stale_completion_events() {
        let peer = peers(1)[0];
        let mut scheduler = RoomDialScheduler::default();
        let now = Instant::now();
        scheduler.reconcile(
            Some((1, HashSet::from([peer]))),
            &HashSet::new(),
            &HashSet::new(),
            now,
        );
        let launch = scheduler.take_ready(now, |_| false).pop().unwrap();

        scheduler.complete(
            RoomDialEvent {
                peer,
                room_generation: 2,
                attempt_id: launch.attempt_id,
            },
            now,
        );
        scheduler.complete(
            RoomDialEvent {
                peer,
                room_generation: launch.room_generation,
                attempt_id: launch.attempt_id.wrapping_add(1),
            },
            now,
        );

        let dial = scheduler.dials.get(&peer).unwrap();
        assert!(dial.in_flight);
        assert_eq!(dial.retries, 0);
    }

    #[test]
    fn defers_a_room_dial_while_a_direct_dial_owns_the_peer() {
        let peer = peers(1)[0];
        let mut scheduler = RoomDialScheduler::default();
        let now = Instant::now();
        scheduler.reconcile(
            Some((1, HashSet::from([peer]))),
            &HashSet::new(),
            &HashSet::new(),
            now,
        );

        assert!(
            scheduler
                .take_ready(now, |dialed| *dialed == peer)
                .is_empty()
        );
        assert_eq!(scheduler.take_ready(now, |_| false).len(), 1);
    }

    #[test]
    fn cancels_replaced_or_removed_generations() {
        let peer = peers(1)[0];
        let mut scheduler = RoomDialScheduler::default();
        let now = Instant::now();
        scheduler.reconcile(
            Some((1, HashSet::from([peer]))),
            &HashSet::new(),
            &HashSet::new(),
            now,
        );
        let first_cancel = scheduler.dials[&peer].cancel.clone();

        scheduler.reconcile(
            Some((2, HashSet::from([peer]))),
            &HashSet::new(),
            &HashSet::new(),
            now,
        );
        let second_cancel = scheduler.dials[&peer].cancel.clone();
        assert!(first_cancel.is_cancelled());
        assert!(!second_cancel.is_cancelled());

        scheduler.reconcile(None, &HashSet::new(), &HashSet::new(), now);
        assert!(second_cancel.is_cancelled());
        assert!(scheduler.dials.is_empty());
    }

    #[test]
    fn backs_off_and_rearms_after_an_admitted_session_disappears() {
        let peer = peers(1)[0];
        let mut scheduler = RoomDialScheduler::default();
        let now = Instant::now();
        let desired = Some((1, HashSet::from([peer])));
        let active = HashSet::from([peer]);

        scheduler.reconcile(desired.clone(), &active, &active, now);
        scheduler.reconcile(desired.clone(), &HashSet::new(), &active, now);
        assert!(scheduler.take_ready(now, |_| false).is_empty());

        scheduler.reconcile(desired, &HashSet::new(), &HashSet::new(), now);
        assert!(scheduler.take_ready(now, |_| false).is_empty());
        let rearmed = scheduler.take_ready(now + ROOM_DIAL_EXISTING_SESSION_BACKOFF, |_| false);
        assert_eq!(rearmed.len(), 1);
        assert_eq!(room_dial_backoff(1), Duration::from_millis(100));
        assert_eq!(room_dial_backoff(2), Duration::from_millis(200));
        assert_eq!(
            room_dial_backoff(99),
            Duration::from_millis(ROOM_DIAL_BACKOFF_MAX_MS)
        );
    }

    #[test]
    fn throttles_session_rearms_with_backoff_per_room_generation() {
        let peer = peers(1)[0];
        let mut scheduler = RoomDialScheduler::default();
        let now = Instant::now();

        assert!(scheduler.rearm(peer, 1, now));
        assert!(!scheduler.rearm(peer, 1, now));
        assert!(scheduler.rearm(peer, 1, now + room_dial_backoff(1)));
        assert!(!scheduler.rearm(peer, 1, now + room_dial_backoff(1)));
        assert!(scheduler.rearm(peer, 2, now + room_dial_backoff(1)));
    }

    /// The manager reconciles every second, also while a member stays or stays away.
    #[test]
    fn reconciling_again_neither_postpones_a_redial_nor_repeats_a_rearm() {
        let peer = peers(1)[0];
        let member = HashSet::from([peer]);
        let nobody = HashSet::new();
        let desired = Some((1, member.clone()));
        let mut scheduler = RoomDialScheduler::default();
        let mut now = Instant::now();
        scheduler.reconcile(desired.clone(), &nobody, &member, now);
        assert!(scheduler.rearm(peer, 1, now));
        scheduler.reconcile(desired.clone(), &nobody, &member, now);
        assert!(!scheduler.rearm(peer, 1, now));

        scheduler.reconcile(desired.clone(), &member, &member, now);
        now += Duration::from_secs(60);
        scheduler.reconcile(desired.clone(), &nobody, &nobody, now);
        let left = now;
        for second in 1..5 {
            now = left + Duration::from_secs(second);
            scheduler.reconcile(desired.clone(), &nobody, &nobody, now);
            assert!(scheduler.take_ready(now, |_| false).is_empty());
        }
        now = left + ROOM_DIAL_EXISTING_SESSION_BACKOFF;
        scheduler.reconcile(desired.clone(), &nobody, &nobody, now);
        assert_eq!(scheduler.take_ready(now, |_| false).len(), 1);

        assert!(scheduler.rearm(peer, 1, now));
        scheduler.reconcile(Some((2, member)), &nobody, &nobody, now);
        assert!(scheduler.rearms.is_empty(), "the next room starts afresh");
    }

    /// Departed members can grow the backoff to its cap. A member that came back and was
    /// admitted has to be re-armed at once when its leg ends again.
    #[test]
    fn an_admission_starts_the_rearm_backoff_over() {
        let [peer, departed] = peers(2)[..] else {
            unreachable!()
        };
        let member = HashSet::from([peer]);
        let nobody = HashSet::new();
        let both = HashSet::from([peer, departed]);
        let desired = Some((1, both.clone()));
        let mut scheduler = RoomDialScheduler::default();
        let mut now = Instant::now();
        scheduler.reconcile(desired.clone(), &nobody, &both, now);
        for _ in 0..10 {
            assert!(scheduler.rearm(peer, 1, now));
            assert!(scheduler.rearm(departed, 1, now));
            now += LONGEST_BACKOFF;
        }
        assert!(scheduler.rearm(peer, 1, now));
        assert!(scheduler.rearm(departed, 1, now));

        scheduler.reconcile(desired.clone(), &member, &both, now);
        scheduler.reconcile(desired, &nobody, &both, now);

        assert!(scheduler.rearm(peer, 1, now));
        assert!(!scheduler.rearm(peer, 1, now));
        now += LONGEST_BACKOFF - Duration::from_millis(1);
        assert!(
            !scheduler.rearm(departed, 1, now),
            "a member that stayed away keeps its backoff"
        );
    }

    /// Every other member is away, and each dial to one runs to its limit.
    #[test]
    fn a_member_of_the_largest_room_is_dialed_within_three_minutes() {
        let members = peers(MAX_ROOM_MEMBERS - 1);
        let mut waiting: HashSet<_> = members.iter().copied().collect();
        let desired = Some((1, waiting.clone()));
        let nobody = HashSet::new();
        let mut scheduler = RoomDialScheduler::default();
        let joined = Instant::now();
        let mut now = joined;

        while !waiting.is_empty() {
            assert!(
                now - joined < Duration::from_secs(180),
                "{} members still wait for their first dial",
                waiting.len()
            );
            scheduler.reconcile(desired.clone(), &nobody, &nobody, now);
            let launches = scheduler.take_ready(now, |_| false);
            now += ROOM_DIAL_TIMEOUT;
            for launch in launches {
                waiting.remove(&launch.peer);
                scheduler.complete(
                    RoomDialEvent {
                        peer: launch.peer,
                        room_generation: launch.room_generation,
                        attempt_id: launch.attempt_id,
                    },
                    now,
                );
            }
        }
    }

    #[test]
    fn every_member_is_dialed_before_an_unreachable_one_is_dialed_again() {
        let members = peers(ROOM_DIAL_CONCURRENCY * 8);
        let desired = Some((1, members.iter().copied().collect()));
        let nobody = HashSet::new();
        let mut scheduler = RoomDialScheduler::default();
        let mut now = Instant::now();

        let mut dialed = HashSet::new();
        while dialed.len() < members.len() {
            scheduler.reconcile(desired.clone(), &nobody, &nobody, now);
            let launches = scheduler.take_ready(now, |_| false);
            assert_eq!(launches.len(), ROOM_DIAL_CONCURRENCY);
            // Each dial fails after its peer's first backoff could have run out.
            now += LONGEST_BACKOFF;
            for launch in launches {
                assert!(
                    dialed.insert(launch.peer),
                    "a member was dialed twice while {} others still waited",
                    members.len() - dialed.len()
                );
                scheduler.complete(
                    RoomDialEvent {
                        peer: launch.peer,
                        room_generation: launch.room_generation,
                        attempt_id: launch.attempt_id,
                    },
                    now,
                );
            }
            now += room_dial_backoff(1);
        }
    }

    /// Only the member with the lower key dials, so one that gave up would leave a member
    /// that comes online later out of the room.
    #[test]
    fn an_absent_member_is_dialed_at_the_longest_backoff_until_it_comes() {
        let peer = peers(1)[0];
        let mut scheduler = RoomDialScheduler::default();
        let mut now = Instant::now();
        scheduler.reconcile(
            Some((1, HashSet::from([peer]))),
            &HashSet::new(),
            &HashSet::new(),
            now,
        );

        let growing = [100, 200, 400, 800, 1_600, 3_200, 6_400, 12_800, 25_600];
        for wait in growing.into_iter().chain([ROOM_DIAL_BACKOFF_MAX_MS; 50]) {
            let launch = scheduler.take_ready(now, |_| false).pop().unwrap();
            scheduler.complete(
                RoomDialEvent {
                    peer,
                    room_generation: launch.room_generation,
                    attempt_id: launch.attempt_id,
                },
                now,
            );
            now += Duration::from_millis(wait - 1);
            assert!(scheduler.take_ready(now, |_| false).is_empty());
            now += Duration::from_millis(1);
        }
    }

    /// A dial that published a session must not lengthen the wait for the next one, however
    /// often that session drops. See `runtime-3` in
    /// docs/findings/2026-12-18-network-race-audit/runtime.md.
    #[test]
    fn keeps_redialing_a_member_whose_every_dial_published_a_session() {
        let peer = peers(1)[0];
        let mut scheduler = RoomDialScheduler::default();
        let mut now = Instant::now();
        let desired = Some((1, HashSet::from([peer])));

        scheduler.reconcile(desired.clone(), &HashSet::new(), &HashSet::new(), now);

        for drops in 0..10 {
            let launch = scheduler
                .take_ready(now, |_| false)
                .pop()
                .unwrap_or_else(|| {
                    panic!(
                        "BUG runtime-3: the redial is late after {drops} dials that each published an hour-long session"
                    )
                });
            // The dial publishes a session and the member stays connected.
            now += Duration::from_secs(1);
            let member = HashSet::from([peer]);
            scheduler.reconcile(desired.clone(), &member, &member, now);
            now += Duration::from_secs(3600);
            // The leg drops. The worker reports the dial only now, when the
            // session it published has ended.
            scheduler.reconcile(desired.clone(), &HashSet::new(), &HashSet::new(), now);
            scheduler.complete(
                RoomDialEvent {
                    peer,
                    room_generation: launch.room_generation,
                    attempt_id: launch.attempt_id,
                },
                now,
            );
            now += ROOM_DIAL_EXISTING_SESSION_BACKOFF;
        }

        assert_eq!(scheduler.take_ready(now, |_| false).len(), 1);
    }

    #[test]
    fn resets_retries_once_per_live_session_transition() {
        let peer = peers(1)[0];
        let mut scheduler = RoomDialScheduler::default();
        let now = Instant::now();
        let member = HashSet::from([peer]);
        let nobody = HashSet::new();
        let desired = Some((1, member.clone()));
        scheduler.reconcile(desired.clone(), &nobody, &nobody, now);

        let failure = scheduler.take_ready(now, |_| false).pop().unwrap();
        scheduler.complete(
            RoomDialEvent {
                peer,
                room_generation: failure.room_generation,
                attempt_id: failure.attempt_id,
            },
            now,
        );
        assert_eq!(scheduler.dials[&peer].retries, 1);

        let now = now + room_dial_backoff(1);
        let success = scheduler.take_ready(now, |_| false).pop().unwrap();
        scheduler.reconcile(desired.clone(), &member, &member, now);
        let completed_id = scheduler.dials[&peer].attempt_id;
        assert_ne!(completed_id, success.attempt_id);
        assert_eq!(scheduler.dials[&peer].retries, 0);
        assert!(!scheduler.is_in_flight(peer));

        scheduler.reconcile(desired.clone(), &member, &member, now);
        assert_eq!(scheduler.dials[&peer].attempt_id, completed_id);

        scheduler.reconcile(desired.clone(), &nobody, &nobody, now);
        assert_eq!(scheduler.dials[&peer].retries, 0);
        let now = now + ROOM_DIAL_EXISTING_SESSION_BACKOFF;
        let too_early = now - Duration::from_millis(1);
        assert!(scheduler.take_ready(too_early, |_| false).is_empty());
        let redial = scheduler.take_ready(now, |_| false).pop().unwrap();
        scheduler.complete(
            RoomDialEvent {
                peer,
                room_generation: success.room_generation,
                attempt_id: success.attempt_id,
            },
            now,
        );
        assert!(
            scheduler.is_in_flight(peer),
            "stale exit must leave the redial in flight"
        );
        assert_eq!(scheduler.dials[&peer].retries, 0);

        scheduler.reconcile(desired, &member, &member, now);
        assert_ne!(scheduler.dials[&peer].attempt_id, redial.attempt_id);
        assert_eq!(scheduler.dials[&peer].retries, 0);
    }
}
