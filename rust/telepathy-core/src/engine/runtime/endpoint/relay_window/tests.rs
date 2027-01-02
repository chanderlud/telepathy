use super::*;
use crate::engine::media::connections::{ConstConnection, TelepathyConnection};
use bytes::Bytes;
use iroh::endpoint::presets;
use iroh::{Endpoint, RelayMode};
use std::collections::VecDeque;
use std::net::Ipv4Addr;

const MTU: u16 = 1200;
const BASE: Duration = Duration::from_millis(40);

/// A path whose shortest round trip is [`BASE`].
struct TestPath {
    window: RelayWindow,
    interval_start: Instant,
}

impl TestPath {
    fn new(relayed: bool, rate_limited: bool) -> Self {
        let factory = factory(rate_limited);
        let mut path = Self {
            window: window(&factory, relayed),
            interval_start: factory.created_at,
        };
        path.interval(&[BASE]);
        path
    }

    /// One packet for each of `rtts` is acknowledged at the start of the next interval.
    fn interval(&mut self, rtts: &[Duration]) -> u64 {
        self.interval_start += ADJUSTMENT_INTERVAL;
        for (index, rtt) in rtts.iter().enumerate() {
            // The first one of an interval ends the interval before it.
            let earlier = u32::from(index + 1 < rtts.len());
            let now = self.interval_start - Duration::from_millis(1) * earlier;
            self.window.observe_round_trip(now, now - *rtt, 1000);
        }
        self.window.window()
    }

    fn sound_limit(&self) -> usize {
        self.window.path.sound_limit.load(Relaxed)
    }
}

fn factory(rate_limited: bool) -> Arc<RelayWindowFactory> {
    let metrics = Arc::new(SocketMetrics::default());
    if rate_limited {
        metrics.relay_conns_ratelimited.inc();
    }
    let factory = Arc::new(RelayWindowFactory::new());
    factory.watch(metrics);
    factory
}

fn window(factory: &Arc<RelayWindowFactory>, relayed: bool) -> RelayWindow {
    let controller = factory.clone().build(factory.created_at, MTU);
    let window = *controller.into_any().downcast::<RelayWindow>().unwrap();
    window.path.relayed.store(relayed, Relaxed);
    window
}

#[test]
fn a_long_queue_shrinks_the_window_only_on_a_relayed_path_the_relay_limits() {
    for (relayed, rate_limited) in [(false, false), (false, true), (true, false)] {
        let mut path = TestPath::new(relayed, rate_limited);
        let initial = path.window.initial_window();
        for _ in 0..5 {
            assert_eq!(path.interval(&[BASE * 20]), initial);
            assert_eq!(path.sound_limit(), usize::MAX);
        }
    }
    let mut path = TestPath::new(true, true);
    let initial = path.window.initial_window();
    assert_eq!(path.interval(&[BASE * 20]), initial / 2);
    assert_eq!(path.interval(&[BASE * 20]), initial / 4);
}

#[test]
fn a_queue_within_the_target_leaves_the_window_alone() {
    let mut path = TestPath::new(true, true);
    let initial = path.window.initial_window();
    assert_eq!(path.interval(&[BASE + TARGET_QUEUE]), initial);
    let above = path.interval(&[BASE + TARGET_QUEUE + Duration::from_millis(19)]);
    assert!(above < initial && above > initial * 8 / 10, "{above}");
}

/// The queue swings within an interval, and a member that acted on its peak alone would
/// yield to the others.
#[test]
fn the_mean_round_trip_of_an_interval_decides_and_only_once() {
    let mut path = TestPath::new(true, true);
    let initial = path.window.initial_window();
    let peak = BASE + TARGET_QUEUE * 2;
    assert_eq!(path.interval(&[BASE, BASE, peak]), initial);

    let shrunk = path.interval(&[BASE * 20]);
    for _ in 0..5 {
        let now = path.interval_start + ADJUSTMENT_INTERVAL / 2;
        path.window.observe_round_trip(now, now - BASE * 20, 1000);
    }
    assert_eq!(path.window.window(), shrunk);
}

#[test]
fn a_shrunk_window_grows_back_by_a_packet_in_each_interval() {
    let mut path = TestPath::new(true, true);
    let initial = path.window.initial_window();
    let shrunk = path.interval(&[BASE * 20]);
    assert_eq!(path.interval(&[BASE]), shrunk + u64::from(MTU));
    for _ in 0..10 {
        path.interval(&[BASE]);
    }
    assert_eq!(path.window.window(), initial);
    assert_eq!(path.sound_limit(), usize::MAX);
}

#[test]
fn the_window_always_holds_a_packet() {
    let mut path = TestPath::new(true, true);
    for _ in 0..8 {
        path.interval(&[BASE * 20]);
    }
    assert_eq!(path.window.window(), u64::from(MTU));
    path.window.on_mtu_update(1452);
    assert_eq!(path.window.window(), 1452);
}

/// The other connections to the relay fill its queue now and then.
#[test]
fn a_queue_that_empties_in_between_does_not_make_the_path_count_as_slower() {
    let mut path = TestPath::new(true, true);
    for _ in 0..5 {
        for _ in 0..ADJUSTMENTS_BEFORE_NEW_BASE - 1 {
            path.interval(&[BASE * 20]);
            assert_eq!(path.window.shortest_rtt, BASE);
        }
        path.interval(&[BASE]);
    }
}

/// The phone moved from Wi-Fi to a slow mobile network, and no window is short enough
/// for the old round trip.
#[test]
fn a_path_that_became_slower_gets_its_window_back() {
    let slower = BASE + TARGET_QUEUE * 2;
    let mut path = TestPath::new(true, true);
    let initial = path.window.initial_window();
    for _ in 0..50 {
        path.interval(&[slower]);
    }
    assert_eq!(path.window.window(), initial);
}

#[test]
fn as_much_sound_may_wait_as_the_path_takes_in_a_tenth_of_a_second() {
    let mut path = TestPath::new(true, true);
    for _ in 0..12 {
        path.interval(&[BASE * 20; 8]);
    }
    // Eight packets of 1000 bytes in each fifth of a second.
    let limit = path.sound_limit();
    assert!((3800..=4000).contains(&limit), "{limit}");
    path.interval(&[BASE * 20; 2]);
    assert!(path.sound_limit() > 3000, "one slow interval counts little");
    for _ in 0..8 {
        path.interval(&[BASE]);
    }
    assert_eq!(path.sound_limit(), usize::from(MTU));
}

#[test]
fn intervals_without_an_acknowledgement_do_not_let_more_sound_wait() {
    let mut path = TestPath::new(true, true);
    for _ in 0..12 {
        path.interval(&[BASE * 20; 8]);
    }
    // Twice as many packets as usual, but the last of them comes four intervals later.
    let now = path.interval_start + Duration::from_millis(1);
    for _ in 0..15 {
        path.window.observe_round_trip(now, now - BASE * 20, 1000);
    }
    path.interval_start += ADJUSTMENT_INTERVAL * 3;
    path.interval(&[BASE * 20]);
    assert!(path.sound_limit() <= 4000, "{}", path.sound_limit());
}

/// The endpoint has run for an hour, which says nothing of the path's rate.
#[test]
fn a_new_connection_starts_with_the_rate_of_its_first_interval() {
    let factory = factory(true);
    let now = factory.created_at + Duration::from_secs(3600);
    let controller = factory.clone().build(now, MTU);
    let window = *controller.into_any().downcast::<RelayWindow>().unwrap();
    window.path.relayed.store(true, Relaxed);
    let mut path = TestPath {
        window,
        interval_start: now,
    };
    path.window.observe_round_trip(now, now - BASE, 0);
    path.interval(&[BASE * 20; 8]);
    assert_eq!(path.sound_limit(), 4000);
}

/// Three members behind one relay that reads 50 kB/s, in a burst every 100 ms. Each has
/// more to send than its window allows.
#[test]
fn members_with_the_same_round_trip_get_the_same_share_of_the_relay() {
    const MEMBERS: usize = 3;
    const MILLISECOND: Duration = Duration::from_millis(1);
    let factory = factory(true);
    let mut windows: Vec<_> = (0..MEMBERS).map(|_| window(&factory, true)).collect();
    let mut in_flight = [0; MEMBERS];
    let mut delivered = [0_u32; MEMBERS];
    let mut waits = Vec::new();
    let mut queue = VecDeque::new();
    let mut acks = Vec::new();
    let mut tokens = 0_i64;
    // A fixed sequence of numbers without a pattern, for the jitter of the network.
    let mut noise = 1_u32;

    for tick in 0..120_000_u32 {
        let now = factory.created_at + MILLISECOND * tick;
        for turn in 0..MEMBERS {
            let member = (turn + tick as usize) % MEMBERS;
            if in_flight[member] + u64::from(MTU) <= windows[member].window() {
                in_flight[member] += u64::from(MTU);
                queue.push_back((member, now));
            }
        }
        if tick % 100 == 0 {
            tokens = (tokens + 5_000).min(5_000);
        }
        while tokens > 0
            && let Some((member, sent)) = queue.pop_front()
        {
            tokens -= i64::from(MTU);
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            acks.push((now + BASE + MILLISECOND * (noise >> 28), member, sent));
            if tick > 20_000 {
                delivered[member] += 1;
                waits.push(now - sent);
            }
        }
        acks.retain(|&(due, member, sent)| {
            if due <= now {
                in_flight[member] -= u64::from(MTU);
                windows[member].observe_round_trip(now, sent, MTU.into());
            }
            due > now
        });
    }

    let fair = delivered.iter().sum::<u32>() / MEMBERS as u32;
    assert!(
        delivered
            .iter()
            .all(|share| share.abs_diff(fair) < fair / 5),
        "{delivered:?}"
    );
    waits.sort();
    let usual = waits[waits.len() / 2];
    assert!(usual < TARGET_QUEUE * 2, "{usual:?}");
}

/// A busy machine can hold the connection's task up for a moment. The endpoint has been
/// limited by a relay before, which says nothing of this path.
#[tokio::test]
async fn a_burst_of_sound_arrives_whole_on_a_direct_path() {
    const FRAMES: u32 = 100;
    let factory = factory(true);
    let bind = || async {
        Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .transport_config(factory.transport_config())
            .alpns(vec![b"burst".to_vec()])
            .clear_ip_transports()
            .bind_addr((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .bind()
            .await
            .unwrap()
    };
    let (app, peer) = (bind().await, bind().await);
    let (to_peer, at_peer) = tokio::join!(app.connect(peer.addr(), b"burst"), async {
        peer.accept().await.unwrap().await.unwrap()
    });
    let mut uplink = ConstConnection::new(to_peer.unwrap(), Arc::default());

    // A second of sound without the codec.
    let frame = Bytes::from(vec![0; 4 + 1 + 960]);
    for _ in 0..FRAMES {
        assert_eq!(uplink.send(frame.clone()), 1);
    }
    for number in 0..FRAMES {
        let packet = tokio::time::timeout(Duration::from_secs(5), at_peer.read_datagram())
            .await
            .unwrap_or_else(|_| panic!("frame {number} is missing"))
            .unwrap();
        assert_eq!(packet[..4], number.to_be_bytes());
    }
}
