mod connections;

pub(crate) use connections::{ConnectionStatistics, MemberLeg, RoomStatistics};

use connections::CallSample;

use crate::engine::frontend_events::FrontendEvents;
use crate::engine::runtime::spawn_task;
use crate::engine::session::SessionState;
use crate::overlay::{CONNECTED, LATENCY, LOSS};
use crate::types::Statistics;
use atomic_float::AtomicF32;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::select;
use tokio::sync::{Mutex, watch};
#[cfg(not(target_family = "wasm"))]
use tokio::time::interval;
use tokio_util::sync::CancellationToken;
use tracing::debug;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::interval;

#[derive(Clone)]
pub(crate) struct StatisticsCollectorState {
    pub(crate) input_rms: Arc<AtomicF32>,
    pub(crate) output_rms: Arc<AtomicF32>,
    pub(crate) loss: Arc<AtomicUsize>,
    connections: CallConnections,
}

impl StatisticsCollectorState {
    /// For a direct call on `session`, or an audio test, which has none.
    pub(crate) fn new(session: Option<&Arc<SessionState>>) -> Self {
        let connection = session.map(|session| session.statistics.clone());
        Self::of(CallConnections::Direct(connection.unwrap_or_default()))
    }

    pub(crate) fn for_room(room: RoomStatistics) -> Self {
        Self::of(CallConnections::Room(room))
    }

    fn of(connections: CallConnections) -> Self {
        Self {
            input_rms: Arc::default(),
            output_rms: Arc::default(),
            loss: Arc::default(),
            connections,
        }
    }
}

#[derive(Clone)]
enum CallConnections {
    Direct(ConnectionStatistics),
    Room(RoomStatistics),
}

impl CallConnections {
    fn sample(&self) -> CallSample {
        match self {
            Self::Direct(connection) => {
                let sample = connection.sample();
                CallSample {
                    latency: sample.latency.unwrap_or_default(),
                    uploaded: sample.uploaded,
                    downloaded: sample.downloaded,
                    members: Vec::new(),
                }
            }
            Self::Room(room) => room.sample(),
        }
    }
}

/// Orders the statistics of successive calls on one handle. A call can start while the
/// collector or the forwarder of an ended call still runs, or before it has run at all.
#[derive(Clone, Default)]
pub(crate) struct StatisticsPosts {
    inner: Arc<StatisticsPostsInner>,
}

impl StatisticsPosts {
    /// Retires every earlier reporter and clears the overlay. Call this before spawning
    /// the collector, because its task may first run after a later call has begun.
    pub(crate) fn begin(&self) -> StatisticsReporter {
        let mut latest_turn = self.inner.latest_turn();
        *latest_turn += 1;
        clear_overlay();
        StatisticsReporter {
            posts: self.inner.clone(),
            turn: *latest_turn,
        }
    }
}

#[derive(Default)]
struct StatisticsPostsInner {
    /// Held while the overlay is written, so an ended call cannot pass its check
    /// and then write over the next call's values.
    latest_turn: StdMutex<u64>,
    posting: Mutex<()>,
}

impl StatisticsPostsInner {
    fn latest_turn(&self) -> std::sync::MutexGuard<'_, u64> {
        self.latest_turn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// One call's access to the overlay and the frontend's statistics. It has no
/// effect once a later call has begun.
#[derive(Clone)]
pub(crate) struct StatisticsReporter {
    posts: Arc<StatisticsPostsInner>,
    turn: u64,
}

impl StatisticsReporter {
    /// Shows on the overlay that the call is connected.
    pub(crate) fn connected(&self) {
        self.update_overlay(|| CONNECTED.store(true, Relaxed));
    }

    fn update_overlay(&self, update: impl FnOnce()) {
        let latest_turn = self.posts.latest_turn();
        if *latest_turn == self.turn {
            update();
        }
    }

    /// Posts `sample`, or returns false once a later call has begun. Posts go out one at
    /// a time, so an ended call's final zeroed sample cannot reset the next call's
    /// meters.
    async fn post(&self, events: &FrontendEvents, sample: Statistics) -> bool {
        let _posting = self.posts.posting.lock().await;
        let is_latest = *self.posts.latest_turn() == self.turn;
        if !is_latest {
            return false;
        }
        events.statistics(sample).await;
        true
    }
}

fn clear_overlay() {
    LATENCY.store(0, Relaxed);
    LOSS.store(0, Relaxed);
    CONNECTED.store(false, Relaxed);
}

/// Samples the call's statistics until `cancel`. A separate task forwards the latest
/// sample, because the call's teardown joins this one and must not wait for the frontend.
pub(crate) async fn statistics_collector(
    state: StatisticsCollectorState,
    events: FrontendEvents,
    cancel: CancellationToken,
    efficient: bool,
    statistics_paused: Arc<AtomicBool>,
    reporter: StatisticsReporter,
) {
    let (samples, latest) = watch::channel(Statistics::default());
    spawn_task(forward_statistics(latest, events, reporter.clone()));
    let mut update_interval = interval(Duration::from_millis(if efficient { 500 } else { 100 }));
    // the interval for the input_max and output_max to decrease
    let mut reset_interval = interval(Duration::from_secs(5));
    let mut input_max = 0_f32;
    let mut output_max = 0_f32;

    loop {
        select! {
            _ = cancel.cancelled() => {
                break;
            }
            _ = update_interval.tick() => {
                let connections = state.connections.sample();
                let loss = state.loss.swap(0, Relaxed);
                reporter.update_overlay(|| {
                    LATENCY.store(connections.latency, Relaxed);
                    LOSS.store(loss, Relaxed);
                });
                if !statistics_paused.load(Relaxed) {
                    samples.send_replace(Statistics {
                        input_level: level_from_window(state.input_rms.swap(0_f32, Relaxed), &mut input_max),
                        output_level: level_from_window(state.output_rms.swap(0_f32, Relaxed), &mut output_max),
                        latency: connections.latency,
                        upload_bandwidth: connections.uploaded,
                        download_bandwidth: connections.downloaded,
                        loss,
                        members: connections.members,
                    });
                }
            }
            _ = reset_interval.tick() => {
                input_max /= 2_f32;
                output_max /= 2_f32;
            }
        }
    }

    samples.send_replace(Statistics::default());
    drop(samples);
    reporter.update_overlay(clear_overlay);
    debug!("statistics collector returning");
}

/// Posts the latest sample whenever it changes, until the collector has ended
/// and its final sample was posted, or a later call has begun.
async fn forward_statistics(
    mut latest: watch::Receiver<Statistics>,
    events: FrontendEvents,
    reporter: StatisticsReporter,
) {
    // `changed` still reports a sample sent just before the collector dropped
    // its sender, so the final zeroed sample is posted.
    while latest.changed().await.is_ok() {
        let sample = latest.borrow_and_update().clone();
        if !reporter.post(&events, sample).await {
            debug!(event = "statistics_forwarder_superseded");
            break;
        }
    }
}

/// Returns the percentage of the max input volume in the window compared to the max volume
fn level_from_window(local_max: f32, max: &mut f32) -> f32 {
    *max = max.max(local_max);
    if *max != 0_f32 {
        let level = local_max / *max;
        if level < 0.01 { 0_f32 } else { level }
    } else {
        0_f32
    }
}

#[cfg(test)]
mod tests;
