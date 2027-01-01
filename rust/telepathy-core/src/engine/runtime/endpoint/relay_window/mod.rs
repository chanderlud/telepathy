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
        let builder = QuicTransportConfig::builder();
        // Browser traffic always uses a WebSocket relay. MTU probes can use up the
        // first burst and leave a hang-up waiting for a timer after the tab closes.
        #[cfg(target_family = "wasm")]
        let builder = builder.mtu_discovery_config(None);
        builder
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
mod tests;
