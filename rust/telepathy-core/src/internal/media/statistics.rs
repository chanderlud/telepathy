use crate::internal::frontend_events::FrontendEvents;
use crate::internal::media::StatisticsCollectorState;
use crate::internal::runtime::spawn_task;
use crate::overlay::{CONNECTED, LATENCY, LOSS};
use crate::types::Statistics;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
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
                let latency = state.latency.load(Relaxed);
                let loss = state.loss.swap(0, Relaxed);
                reporter.update_overlay(|| {
                    LATENCY.store(latency, Relaxed);
                    LOSS.store(loss, Relaxed);
                });
                if !statistics_paused.load(Relaxed) {
                    samples.send_replace(Statistics {
                        input_level: level_from_window(state.input_rms.swap(0_f32, Relaxed), &mut input_max),
                        output_level: level_from_window(state.output_rms.swap(0_f32, Relaxed), &mut output_max),
                        latency,
                        upload_bandwidth: state.upload_bandwidth.load(Relaxed),
                        download_bandwidth: state.download_bandwidth.load(Relaxed),
                        loss,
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
mod tests {
    use super::*;
    use crate::internal::callbacks::EventAnswer;
    use crate::types::CoreEvent;
    use tokio::sync::Notify;
    use tokio::time::{sleep, timeout};

    /// Signals that a held post started, and releases it.
    type Hold = Option<(Arc<Notify>, Arc<Notify>)>;

    /// How far a finished room's collector has come when the next call starts.
    #[derive(Clone, Copy, PartialEq)]
    enum Handover {
        Joined,
        /// It has not noticed that its room ended. The room controller releases
        /// the slot before it joins the collector.
        Running,
        /// Its task was spawned but has not run yet.
        NeverPolled,
    }

    /// Records each posted latency. `hold` keeps the first post in flight, like a
    /// frontend that is slow to answer.
    fn frontend(posted: Arc<StdMutex<Vec<usize>>>, hold: Arc<StdMutex<Hold>>) -> FrontendEvents {
        FrontendEvents::new(Arc::new(move |event| {
            let CoreEvent::Statistics(stats) = event else {
                return Box::pin(async { Ok(()) }) as EventAnswer;
            };
            let hold = hold.lock().unwrap().take();
            let posted = Arc::clone(&posted);
            Box::pin(async move {
                if let Some((posting, release)) = hold {
                    posting.notify_one();
                    release.notified().await;
                }
                posted.lock().unwrap().push(stats.latency);
                Ok(())
            })
        }))
    }

    fn call_state(latency: usize) -> StatisticsCollectorState {
        let state = StatisticsCollectorState::new(None);
        state.latency.store(latency, Relaxed);
        state
    }

    #[tokio::test(start_paused = true)]
    async fn an_ended_call_never_posts_after_the_next_call_starts() {
        let posts = StatisticsPosts::default();
        let posted = Arc::new(StdMutex::new(Vec::new()));
        let (posting, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));

        // The first call's post is in flight when the call ends, so its final
        // zeroed sample waits behind it.
        let first_stop = CancellationToken::new();
        let first = tokio::spawn(statistics_collector(
            call_state(7),
            frontend(
                Arc::clone(&posted),
                Arc::new(StdMutex::new(Some((
                    Arc::clone(&posting),
                    Arc::clone(&release),
                )))),
            ),
            first_stop.clone(),
            false,
            Arc::default(),
            posts.begin(),
        ));
        posting.notified().await;
        first_stop.cancel();
        first.await.unwrap();

        let second_stop = CancellationToken::new();
        let second = tokio::spawn(statistics_collector(
            call_state(42),
            frontend(Arc::clone(&posted), Arc::default()),
            second_stop.clone(),
            false,
            Arc::default(),
            posts.begin(),
        ));
        release.notify_one();
        let second_call_posts = async {
            while posted
                .lock()
                .unwrap()
                .iter()
                .filter(|&&latency| latency == 42)
                .count()
                < 5
            {
                sleep(Duration::from_millis(100)).await;
            }
        };
        timeout(Duration::from_secs(30), second_call_posts)
            .await
            .expect("the second call posts its samples");
        second_stop.cancel();
        second.await.unwrap();
        // The second call's final zeroed sample is posted after its last sample.
        let final_post = async {
            while posted.lock().unwrap().last() != Some(&0) {
                sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(Duration::from_secs(30), final_post)
            .await
            .expect("the second call posts its final sample");

        let posted = posted.lock().unwrap().clone();
        let (first_sample, rest) = posted.split_first().unwrap();
        let (final_sample, second_call) = rest.split_last().unwrap();
        assert_eq!(*first_sample, 7, "{posted:?}");
        assert!(
            second_call.iter().all(|&latency| latency == 42),
            "the first call must not post between the second call's samples: {posted:?}"
        );
        assert_eq!(*final_sample, 0, "{posted:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn mediax_01_a_finished_rooms_collector_keeps_the_next_calls_overlay() {
        for handover in [Handover::Joined, Handover::Running] {
            overlay_survives(handover).await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn mediax_01_a_collector_that_first_runs_after_the_next_call_started_is_ignored() {
        overlay_survives(Handover::NeverPolled).await;
    }

    async fn overlay_survives(handover: Handover) {
        let posts = StatisticsPosts::default();
        let posted = Arc::new(StdMutex::new(Vec::new()));
        let room_stop = CancellationToken::new();
        let mut room = Box::pin(statistics_collector(
            call_state(7),
            frontend(Arc::clone(&posted), Arc::default()),
            room_stop.clone(),
            false,
            Arc::default(),
            posts.begin(),
        ));
        if handover != Handover::NeverPolled {
            assert!(futures_util::poll!(&mut room).is_pending());
            assert_eq!(LATENCY.load(Relaxed), 7);
            room_stop.cancel();
        }
        if handover == Handover::Joined {
            room.as_mut().await;
        }

        let call_stop = CancellationToken::new();
        let reporter = posts.begin();
        reporter.connected();
        // Efficiency mode samples every 500 ms, so a cleared value stays visible.
        let call = tokio::spawn(statistics_collector(
            call_state(42),
            frontend(Arc::clone(&posted), Arc::default()),
            call_stop.clone(),
            true,
            Arc::default(),
            reporter,
        ));
        sleep(Duration::from_millis(10)).await;
        assert_eq!(LATENCY.load(Relaxed), 42);
        if handover == Handover::NeverPolled {
            assert!(futures_util::poll!(&mut room).is_pending());
            assert_eq!(
                LATENCY.load(Relaxed),
                42,
                "the old room's sample is ignored"
            );
            room_stop.cancel();
        }
        if handover != Handover::Joined {
            room.await;
        }
        assert_eq!((LATENCY.load(Relaxed), CONNECTED.load(Relaxed)), (42, true));

        call_stop.cancel();
        call.await.unwrap();
        assert_eq!((LATENCY.load(Relaxed), CONNECTED.load(Relaxed)), (0, false));
        sleep(Duration::from_millis(10)).await;
        assert_eq!(posted.lock().unwrap().last(), Some(&0));
        assert!(posted.lock().unwrap().contains(&42));
    }
    #[test]
    fn a_level_is_relative_to_the_loudest_recent_one() {
        let mut loudest = 0.0;
        for (level, expected) in [
            (0.0, 0.0),
            (200.0, 1.0),
            (100.0, 0.5),
            (2.0, 0.01),
            (1.9, 0.0),
            (400.0, 1.0),
            (100.0, 0.25),
        ] {
            assert_eq!(
                level_from_window(level, &mut loudest),
                expected,
                "{level} of {loudest}"
            );
        }
    }

    /// Samples arrive every 100 ms, so each step below lies between two of them. The first
    /// one is left out, because the loudest level may halve right before or after it.
    #[tokio::test(start_paused = true)]
    async fn samples_carry_what_happened_since_the_last_one_and_stop_while_paused() {
        let posted = Arc::new(StdMutex::new(Vec::<Statistics>::new()));
        let events = {
            let posted = posted.clone();
            FrontendEvents::new(Arc::new(move |event| {
                if let CoreEvent::Statistics(sample) = event {
                    posted.lock().unwrap().push(sample);
                }
                Box::pin(async { Ok(()) }) as EventAnswer
            }))
        };
        let state = call_state(30);
        state.upload_bandwidth.store(1_000, Relaxed);
        state.download_bandwidth.store(2_000, Relaxed);
        let paused = Arc::new(AtomicBool::new(false));
        let stop = CancellationToken::new();
        let set = |input: f32, output: f32, loss: usize| {
            state.input_rms.store(input, Relaxed);
            state.output_rms.store(output, Relaxed);
            state.loss.store(loss, Relaxed);
        };
        let latest = || posted.lock().unwrap().last().cloned().unwrap();
        let collector = tokio::spawn(statistics_collector(
            state.clone(),
            events,
            stop.clone(),
            false,
            paused.clone(),
            StatisticsPosts::default().begin(),
        ));

        sleep(Duration::from_millis(50)).await;
        set(100.0, 0.5, 480);
        sleep(Duration::from_millis(100)).await;
        let first = latest();
        assert_eq!((first.input_level, first.output_level), (1.0, 1.0));
        assert_eq!(
            (first.latency, first.loss, LOSS.load(Relaxed)),
            (30, 480, 480)
        );
        assert_eq!(
            (first.upload_bandwidth, first.download_bandwidth),
            (1_000, 2_000)
        );

        set(25.0, 0.25, 0);
        sleep(Duration::from_millis(100)).await;
        let second = latest();
        assert_eq!(
            (second.input_level, second.output_level, second.loss),
            (0.25, 0.5, 0)
        );

        paused.store(true, Relaxed);
        let posts = posted.lock().unwrap().len();
        set(50.0, 0.0, 960);
        sleep(Duration::from_millis(100)).await;
        assert_eq!(posted.lock().unwrap().len(), posts);
        assert_eq!(
            LOSS.load(Relaxed),
            960,
            "the overlay goes on while the app is hidden"
        );
        paused.store(false, Relaxed);
        sleep(Duration::from_millis(100)).await;
        assert_eq!((latest().input_level, latest().loss), (0.5, 0));

        // The loudest level halves every five seconds, here from 100 to 50.
        sleep(Duration::from_millis(4_600)).await;
        set(25.0, 0.25, 0);
        sleep(Duration::from_millis(100)).await;
        assert_eq!((latest().input_level, latest().output_level), (0.5, 1.0));

        stop.cancel();
        collector.await.unwrap();
        sleep(Duration::from_millis(10)).await;
        assert_eq!((latest().latency, latest().upload_bandwidth), (0, 0));
        assert_eq!(LOSS.load(Relaxed), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn efficiency_mode_samples_twice_a_second() {
        for (efficient, expected) in [(false, 20), (true, 4)] {
            let posted = Arc::new(StdMutex::new(Vec::new()));
            let stop = CancellationToken::new();
            let collector = tokio::spawn(statistics_collector(
                call_state(1),
                frontend(posted.clone(), Arc::default()),
                stop.clone(),
                efficient,
                Arc::default(),
                StatisticsPosts::default().begin(),
            ));
            sleep(Duration::from_millis(1_950)).await;
            assert_eq!(
                posted.lock().unwrap().len(),
                expected,
                "efficient: {efficient}"
            );
            stop.cancel();
            collector.await.unwrap();
        }
    }
}
