//! Keeps what an endpoint sends from waiting in front of a relay that limits its rate.
//!
//! Such a relay reads the endpoint's TCP connection more slowly and loses nothing. Cubic
//! reacts only to loss, so it would let the queue in that connection grow without end.

use iroh::endpoint::{
    Connection, Controller, ControllerFactory, ControllerMetrics, PathId, QuicTransportConfig,
    RttEstimator,
};
use iroh::metrics::SocketMetrics;
use noq_proto::congestion::{Cubic, CubicConfig};
use std::any::Any;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
#[cfg(not(target_family = "wasm"))]
use std::time::Instant;
#[cfg(target_family = "wasm")]
use web_time::Instant;

/// noq's default. [`SoundBacklog`] needs the size to tell how much of the buffer is in use.
const DATAGRAM_SEND_BUFFER: usize = 1024 * 1024;

/// How long a packet may wait in front of a relay that limits this endpoint.
const TARGET_QUEUE: Duration = Duration::from_millis(150);

/// How long sound may wait in the datagram buffer while a relay limits this endpoint. The
/// window varies, so the wait can be several times as long for a moment.
const MAX_SOUND_WAIT: Duration = Duration::from_millis(100);

/// All connections of an endpoint adjust at the same times. They share the queue in front
/// of the relay, and one that always looked at its peaks would yield to the others.
const ADJUSTMENT_INTERVAL: Duration = Duration::from_millis(200);

/// A lookup copies the path's controller, so it is not made for every frame.
const FRAMES_PER_LOOKUP: u32 = 100;

/// Adjustments in a row that leave the smallest window too slow before the shortest round
/// trip counts as outdated, as after a change to a slower network.
const ADJUSTMENTS_BEFORE_NEW_BASE: u32 = 10;

/// Builds the congestion controllers of one endpoint.
#[derive(Debug)]
pub(super) struct RelayWindowFactory {
    /// Counts the relay connections that reported a rate limit.
    metrics: Arc<OnceLock<Arc<SocketMetrics>>>,
    /// Where the common adjustment intervals start.
    created_at: Instant,
}

impl RelayWindowFactory {
    pub(super) fn new() -> Self {
        Self {
            metrics: Arc::default(),
            created_at: Instant::now(),
        }
    }

    pub(super) fn transport_config(self: &Arc<Self>) -> QuicTransportConfig {
        QuicTransportConfig::builder()
            .datagram_send_buffer_size(DATAGRAM_SEND_BUFFER)
            .congestion_controller_factory(self.clone())
            .build()
    }

    /// Supplies the metrics of the endpoint, which exist only once it is bound.
    pub(super) fn watch(&self, metrics: Arc<SocketMetrics>) {
        _ = self.metrics.set(metrics);
    }
}

impl ControllerFactory for RelayWindowFactory {
    fn build(self: Arc<Self>, now: Instant, current_mtu: u16) -> Box<dyn Controller> {
        Box::new(RelayWindow {
            cubic: Cubic::new(Arc::new(CubicConfig::default()), now, current_mtu),
            mtu: current_mtu.into(),
            metrics: self.metrics.clone(),
            path: Arc::new(PathState {
                relayed: AtomicBool::new(false),
                sound_limit: AtomicUsize::new(usize::MAX),
            }),
            intervals_from: self.created_at,
            interval: adjustment_interval(self.created_at, now),
            rtt_sum: Duration::ZERO,
            rtt_samples: 0,
            acked_bytes: 0,
            bytes_per_interval: None,
            shortest_rtt: Duration::MAX,
            limit: None,
            adjustments_at_minimum: 0,
        })
    }
}

/// What a controller shares with its copies, which [`Connection::congestion_state`] returns.
#[derive(Debug)]
struct PathState {
    relayed: AtomicBool,
    /// The bytes of sound that may wait for this path, or `usize::MAX` without a limit.
    sound_limit: AtomicUsize,
}

/// Cubic with an upper limit on its window while a relay limits this endpoint.
#[derive(Clone, Debug)]
struct RelayWindow {
    cubic: Cubic,
    mtu: u64,
    metrics: Arc<OnceLock<Arc<SocketMetrics>>>,
    path: Arc<PathState>,
    intervals_from: Instant,
    /// The number of the interval that the samples below belong to.
    interval: u128,
    rtt_sum: Duration,
    rtt_samples: u32,
    acked_bytes: u64,
    /// What the path takes in one interval, smoothed over the last few.
    bytes_per_interval: Option<f64>,
    shortest_rtt: Duration,
    limit: Option<u64>,
    adjustments_at_minimum: u32,
}

impl RelayWindow {
    fn is_rate_limited(&self) -> bool {
        self.path.relayed.load(Relaxed)
            && self
                .metrics
                .get()
                .is_some_and(|metrics| metrics.relay_conns_ratelimited.get() > 0)
    }

    /// Adjusts the limit once in each interval, to the mean round trip in it.
    fn observe_round_trip(&mut self, now: Instant, sent: Instant, bytes: u64) {
        let rtt = now.saturating_duration_since(sent);
        self.shortest_rtt = self.shortest_rtt.min(rtt);
        self.rtt_sum += rtt;
        self.rtt_samples += 1;
        self.acked_bytes += bytes;
        let interval = adjustment_interval(self.intervals_from, now);
        if interval == self.interval {
            return;
        }
        // Intervals without an acknowledgement have passed unseen.
        let intervals = interval.saturating_sub(self.interval).max(1);
        self.interval = interval;
        let mean_rtt = self.rtt_sum / self.rtt_samples;
        self.rtt_sum = Duration::ZERO;
        self.rtt_samples = 0;
        let acked = std::mem::take(&mut self.acked_bytes) as f64 / intervals as f64;
        let average = self.bytes_per_interval.unwrap_or(acked);
        let bytes_per_interval = average + (acked - average) / 4.0;
        self.bytes_per_interval = Some(bytes_per_interval);

        if self.is_rate_limited() {
            self.adjust_limit(mean_rtt);
        } else {
            self.limit = None;
        }
        let sound_limit = self.limit.map_or(usize::MAX, |_| {
            let wait = MAX_SOUND_WAIT.as_secs_f64() / ADJUSTMENT_INTERVAL.as_secs_f64();
            // Less than a packet would leave packets half empty.
            ((bytes_per_interval * wait) as usize).max(self.mtu as usize)
        });
        self.path.sound_limit.store(sound_limit, Relaxed);
    }

    /// Shrinks the window in proportion to a queue that is too long and otherwise grows it
    /// by a packet, which lets the connections that share a relay converge.
    fn adjust_limit(&mut self, rtt: Duration) {
        let target = self.shortest_rtt + TARGET_QUEUE;
        if rtt <= target {
            self.adjustments_at_minimum = 0;
            self.limit = self
                .limit
                .map(|limit| limit + self.mtu)
                .filter(|limit| *limit < self.cubic.window());
            return;
        }

        let window = self.window();
        if window == self.mtu {
            self.adjustments_at_minimum += 1;
            if self.adjustments_at_minimum == ADJUSTMENTS_BEFORE_NEW_BASE {
                self.adjustments_at_minimum = 0;
                self.shortest_rtt = rtt;
            }
        }
        let scale = (target.as_secs_f64() / rtt.as_secs_f64()).max(0.5);
        self.limit = Some(((window as f64 * scale) as u64).max(self.mtu));
    }
}

impl Controller for RelayWindow {
    fn on_ack(
        &mut self,
        now: Instant,
        sent: Instant,
        bytes: u64,
        pn: u64,
        app_limited: bool,
        rtt: &RttEstimator,
    ) {
        // Cubic must not grow while its window is not the one in use.
        let app_limited = app_limited || self.limit.is_some();
        self.cubic.on_ack(now, sent, bytes, pn, app_limited, rtt);

        self.observe_round_trip(now, sent, bytes);
    }

    fn on_congestion_event(
        &mut self,
        now: Instant,
        sent: Instant,
        is_persistent_congestion: bool,
        is_ecn: bool,
        lost_bytes: u64,
        largest_lost_pn: u64,
    ) {
        self.cubic.on_congestion_event(
            now,
            sent,
            is_persistent_congestion,
            is_ecn,
            lost_bytes,
            largest_lost_pn,
        );
    }

    fn on_spurious_congestion_event(&mut self) {
        self.cubic.on_spurious_congestion_event();
    }

    fn on_mtu_update(&mut self, new_mtu: u16) {
        self.mtu = new_mtu.into();
        // A packet has to fit, or nothing is sent any more.
        self.limit = self.limit.map(|limit| limit.max(self.mtu));
        self.cubic.on_mtu_update(new_mtu);
    }

    fn window(&self) -> u64 {
        let window = self.cubic.window();
        self.limit.map_or(window, |limit| limit.min(window))
    }

    fn metrics(&self) -> ControllerMetrics {
        let mut metrics = self.cubic.metrics();
        metrics.congestion_window = self.window();
        metrics
    }

    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(self.clone())
    }

    fn initial_window(&self) -> u64 {
        self.cubic.initial_window()
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

/// Tells whether sound for a connection waits too long already, so that a new frame is
/// better left out. That is so only behind a relay that limits this endpoint.
#[derive(Default)]
pub(crate) struct SoundBacklog {
    path: Option<Arc<PathState>>,
    frames_until_lookup: u32,
}

impl SoundBacklog {
    /// Asked once for each frame of `connection`.
    pub(crate) fn is_full(&mut self, connection: &Connection) -> bool {
        if self.frames_until_lookup == 0 {
            self.frames_until_lookup = FRAMES_PER_LOOKUP;
            self.path = relay_in_use(connection).and_then(|path| path_state(connection, path));
        }
        self.frames_until_lookup -= 1;

        let limit = self
            .path
            .as_ref()
            .map_or(usize::MAX, |path| path.sound_limit.load(Relaxed));
        if limit == usize::MAX {
            return false;
        }
        let waiting = DATAGRAM_SEND_BUFFER.saturating_sub(connection.datagram_send_buffer_space());
        // The connection can have changed to a direct path since the lookup.
        waiting > limit && relay_in_use(connection).is_some()
    }
}

/// The number of the adjustment interval that `now` is in.
fn adjustment_interval(intervals_from: Instant, now: Instant) -> u128 {
    let elapsed = now.saturating_duration_since(intervals_from);
    elapsed.as_nanos() / ADJUSTMENT_INTERVAL.as_nanos()
}

/// Tells the congestion controller of a path that it leads through a relay, which the
/// controller cannot see. It does nothing on a connection with another controller.
pub(crate) fn mark_relayed(connection: &Connection, path: PathId) {
    if let Some(state) = path_state(connection, path) {
        state.relayed.store(true, Relaxed);
    }
}

/// The path that `connection` sends on, if it leads through a relay.
fn relay_in_use(connection: &Connection) -> Option<PathId> {
    let paths = connection.paths();
    let path = paths.iter().find(|path| path.is_selected())?;
    path.is_relay().then(|| path.id())
}

fn path_state(connection: &Connection, path: PathId) -> Option<Arc<PathState>> {
    let controller = connection.congestion_state(path)?.into_any();
    let window = controller.downcast::<RelayWindow>().ok()?;
    Some(window.path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::media::connections::{ConstConnection, TelepathyConnection};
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
        let frame = Bytes::from(vec![0; 960]);
        for _ in 0..FRAMES {
            assert_eq!(uplink.send(&frame), 1);
        }
        for number in 0..FRAMES {
            let packet = tokio::time::timeout(Duration::from_secs(5), at_peer.read_datagram())
                .await
                .unwrap_or_else(|_| panic!("frame {number} is missing"))
                .unwrap();
            assert_eq!(packet[..4], number.to_be_bytes());
        }
    }
}
