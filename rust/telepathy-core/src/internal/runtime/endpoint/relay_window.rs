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
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
#[cfg(not(target_family = "wasm"))]
use std::time::Instant;
#[cfg(target_family = "wasm")]
use web_time::Instant;

/// About 250 ms of encoded sound. The oldest datagram is dropped when the buffer is full,
/// so this also bounds how old the sound in it gets. It has to hold the largest datagram.
const DATAGRAM_SEND_BUFFER: usize = 8 * 1024;

/// How long a packet may wait in front of a relay that limits this endpoint.
const TARGET_QUEUE: Duration = Duration::from_millis(150);

/// Adjustments in a row that leave the smallest window too slow before the shortest round
/// trip counts as outdated, as after a change to a slower network.
const ROUNDS_BEFORE_NEW_BASE: u32 = 10;

/// Builds the congestion controllers of one endpoint.
#[derive(Debug, Default)]
pub(super) struct RelayWindowFactory {
    /// Counts the relay connections that reported a rate limit.
    metrics: Arc<OnceLock<Arc<SocketMetrics>>>,
}

impl RelayWindowFactory {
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
            relayed: Arc::default(),
            shortest_rtt: Duration::MAX,
            limit: None,
            adjusted_at: None,
            rounds_at_minimum: 0,
        })
    }
}

/// Cubic with an upper limit on its window while a relay limits this endpoint.
#[derive(Clone, Debug)]
struct RelayWindow {
    cubic: Cubic,
    mtu: u64,
    metrics: Arc<OnceLock<Arc<SocketMetrics>>>,
    /// Shared with the copies that [`Connection::congestion_state`] returns.
    relayed: Arc<AtomicBool>,
    shortest_rtt: Duration,
    limit: Option<u64>,
    /// Only a packet sent after the last adjustment shows its effect.
    adjusted_at: Option<Instant>,
    rounds_at_minimum: u32,
}

impl RelayWindow {
    fn is_rate_limited(&self) -> bool {
        self.relayed.load(Relaxed)
            && self
                .metrics
                .get()
                .is_some_and(|metrics| metrics.relay_conns_ratelimited.get() > 0)
    }

    /// Adjusts the limit once for each round trip.
    fn observe_round_trip(&mut self, now: Instant, sent: Instant) {
        let rtt = now.saturating_duration_since(sent);
        self.shortest_rtt = self.shortest_rtt.min(rtt);
        if self.adjusted_at.is_some_and(|adjusted| sent < adjusted) {
            return;
        }
        self.adjusted_at = Some(now);
        if self.is_rate_limited() {
            self.adjust_limit(rtt);
        } else {
            self.limit = None;
        }
    }

    /// Shrinks the window in proportion to a queue that is too long and otherwise grows it
    /// by one packet, which lets the connections that share a relay converge.
    fn adjust_limit(&mut self, rtt: Duration) {
        let target = self.shortest_rtt + TARGET_QUEUE;
        if rtt <= target {
            self.rounds_at_minimum = 0;
            self.limit = self
                .limit
                .map(|limit| limit + self.mtu)
                .filter(|limit| *limit < self.cubic.window());
            return;
        }

        let window = self.window();
        if window == self.mtu {
            self.rounds_at_minimum += 1;
            if self.rounds_at_minimum == ROUNDS_BEFORE_NEW_BASE {
                self.rounds_at_minimum = 0;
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

        self.observe_round_trip(now, sent);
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

/// Tells the congestion controller of a path that it leads through a relay, which the
/// controller cannot see. It does nothing on a connection with another controller.
pub(crate) fn mark_relayed(connection: &Connection, path: PathId) {
    let window = connection
        .congestion_state(path)
        .and_then(|controller| controller.into_any().downcast::<RelayWindow>().ok());
    if let Some(window) = window {
        window.relayed.store(true, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MTU: u16 = 1200;
    const BASE: Duration = Duration::from_millis(40);

    /// A path whose first round trip took [`BASE`].
    struct TestPath {
        window: RelayWindow,
        now: Instant,
    }

    impl TestPath {
        fn new(relayed: bool, rate_limited: bool) -> Self {
            let metrics = Arc::new(SocketMetrics::default());
            if rate_limited {
                metrics.relay_conns_ratelimited.inc();
            }
            let factory = Arc::new(RelayWindowFactory::default());
            factory.watch(metrics);
            let now = Instant::now();
            let controller = factory.build(now, MTU);
            let window = *controller.into_any().downcast::<RelayWindow>().unwrap();
            window.relayed.store(relayed, Relaxed);
            let mut path = Self { window, now };
            path.round_trip(BASE);
            path
        }

        /// A packet is sent now and acknowledged after `rtt`.
        fn round_trip(&mut self, rtt: Duration) -> u64 {
            let sent = self.now;
            self.now += rtt;
            self.window.observe_round_trip(self.now, sent);
            self.window.window()
        }
    }

    #[test]
    fn a_long_queue_shrinks_the_window_only_on_a_relayed_path_the_relay_limits() {
        for (relayed, rate_limited) in [(false, false), (false, true), (true, false)] {
            let mut path = TestPath::new(relayed, rate_limited);
            let initial = path.window.initial_window();
            for _ in 0..5 {
                assert_eq!(path.round_trip(BASE * 20), initial);
            }
        }
        let mut path = TestPath::new(true, true);
        let initial = path.window.initial_window();
        assert_eq!(path.round_trip(BASE * 20), initial / 2);
        assert_eq!(path.round_trip(BASE * 20), initial / 4);
    }

    #[test]
    fn a_queue_within_the_target_leaves_the_window_alone() {
        let mut path = TestPath::new(true, true);
        let initial = path.window.initial_window();
        assert_eq!(path.round_trip(BASE + TARGET_QUEUE), initial);
        let above = path.round_trip(BASE + TARGET_QUEUE + Duration::from_millis(19));
        assert!(above < initial && above > initial * 8 / 10, "{above}");
    }

    #[test]
    fn a_shrunk_window_grows_back_by_a_packet_for_each_round_trip() {
        let mut path = TestPath::new(true, true);
        let initial = path.window.initial_window();
        let shrunk = path.round_trip(BASE * 20);
        assert_eq!(path.round_trip(BASE), shrunk + u64::from(MTU));
        for _ in 0..10 {
            path.round_trip(BASE);
        }
        assert_eq!(path.window.window(), initial);
        assert_eq!(path.window.limit, None);
    }

    /// They waited in the queue of the larger window, so they say nothing of the new one.
    #[test]
    fn packets_sent_before_an_adjustment_do_not_cause_another() {
        let mut path = TestPath::new(true, true);
        let sent = path.now;
        let shrunk = path.round_trip(BASE * 20);
        for _ in 0..5 {
            path.now += Duration::from_millis(1);
            path.window.observe_round_trip(path.now, sent);
        }
        assert_eq!(path.window.window(), shrunk);
    }

    #[test]
    fn the_window_always_holds_a_packet() {
        let mut path = TestPath::new(true, true);
        for _ in 0..8 {
            path.round_trip(BASE * 20);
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
            for _ in 0..ROUNDS_BEFORE_NEW_BASE - 1 {
                path.round_trip(BASE * 20);
                assert_eq!(path.window.shortest_rtt, BASE);
            }
            path.round_trip(BASE);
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
            path.round_trip(slower);
        }
        assert_eq!(path.window.window(), initial);
    }
}
