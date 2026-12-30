use super::*;
use crate::engine::room::MAX_ROOM_MEMBERS;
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
