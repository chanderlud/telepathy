use crate::internal::callbacks::CoreStatisticsCallback;
use crate::internal::media::StatisticsCollectorState;
use crate::internal::runtime::spawn_task;
use crate::overlay::{CONNECTED, LATENCY, LOSS};
use crate::types::Statistics;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed, Ordering::SeqCst};
use std::time::Duration;
use tokio::select;
use tokio::sync::{Mutex, watch};
#[cfg(not(target_family = "wasm"))]
use tokio::time::interval;
use tokio_util::sync::CancellationToken;
use tracing::debug;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::interval;

/// Orders the statistics posts of successive calls on one handle. Every call
/// shares the frontend's statistics callback, and each call's forwarder can be
/// held up in `post` while the next call starts. Each collector takes a newer
/// turn, and forwarders post one at a time and only while their turn is the
/// latest, so an ended call's final zeroed sample can never land after the next
/// call's samples and reset its meters.
#[derive(Clone, Default)]
pub(crate) struct StatisticsPosts {
    inner: Arc<StatisticsPostsInner>,
}

#[derive(Default)]
struct StatisticsPostsInner {
    latest_turn: AtomicU64,
    posting: Mutex<()>,
}

impl StatisticsPosts {
    /// Takes the newest turn, which retires every earlier collector's posts.
    fn begin(&self) -> u64 {
        self.inner.latest_turn.fetch_add(1, SeqCst) + 1
    }

    /// Posts `sample` for `turn`, or returns false once a newer collector began.
    async fn post<C: CoreStatisticsCallback>(
        &self,
        turn: u64,
        callback: &C,
        sample: Statistics,
    ) -> bool {
        let _posting = self.inner.posting.lock().await;
        if self.inner.latest_turn.load(SeqCst) != turn {
            return false;
        }
        callback.post(sample).await;
        true
    }
}

/// Collects statistics from throughout the application, processes them, and provides them to the frontend
///
/// Statistics are a level, so the collector publishes each sample to a slot that
/// one forwarder task posts to the frontend. A frontend that stops answering
/// `post` makes the forwarder skip stale samples; it never holds the collector,
/// which the call's teardown joins. [`StatisticsPosts`] keeps an older call's
/// forwarder from posting after this one starts.
pub(crate) async fn statistics_collector<C: CoreStatisticsCallback + Send + Sync + 'static>(
    state: StatisticsCollectorState,
    callback: C,
    cancel: CancellationToken,
    efficient: bool,
    statistics_paused: Arc<AtomicBool>,
    posts: StatisticsPosts,
) {
    let (samples, latest) = watch::channel(Statistics::default());
    let turn = posts.begin();
    spawn_task(forward_statistics(latest, callback, posts, turn));
    // the interval for statistics updates
    let mut update_interval = interval(Duration::from_millis(if efficient { 500 } else { 100 }));
    // the interval for the input_max and output_max to decrease
    let mut reset_interval = interval(Duration::from_secs(5));
    // max input RMS
    let mut input_max = 0_f32;
    // max output RMS
    let mut output_max = 0_f32;

    loop {
        select! {
            _ = cancel.cancelled() => {
                break;
            }
            _ = update_interval.tick() => {
                let latency = state.latency.load(Relaxed);
                let loss = state.loss.swap(0, Relaxed);
                // update overlay statistics
                LATENCY.store(latency, Relaxed);
                LOSS.store(loss, Relaxed);
                // only post statistics if not paused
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

    // zero out the statistics when the collector ends
    samples.send_replace(Statistics::default());
    drop(samples);
    LATENCY.store(0, Relaxed);
    LOSS.store(0, Relaxed);
    CONNECTED.store(false, Relaxed);
    debug!("statistics collector returning");
}

/// Posts the latest sample whenever it changes, until the collector has ended
/// and its final sample was posted, or a newer collector took over.
async fn forward_statistics<C: CoreStatisticsCallback>(
    mut latest: watch::Receiver<Statistics>,
    callback: C,
    posts: StatisticsPosts,
    turn: u64,
) {
    // `changed` still reports a sample sent just before the collector dropped
    // its sender, so the final zeroed sample is posted.
    while latest.changed().await.is_ok() {
        let sample = latest.borrow_and_update().clone();
        if !posts.post(turn, &callback, sample).await {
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
    use std::sync::Mutex as StdMutex;
    use tokio::sync::Notify;
    use tokio::time::{sleep, timeout};

    /// Signals that a held post started, and releases it.
    type Hold = Option<(Arc<Notify>, Arc<Notify>)>;

    /// The frontend's statistics callback, shared by successive calls. It records
    /// each posted latency. A held callback keeps its first post in flight until
    /// `release` fires, like a frontend that is slow to answer.
    #[derive(Clone)]
    struct Frontend {
        posted: Arc<StdMutex<Vec<usize>>>,
        hold: Arc<StdMutex<Hold>>,
    }

    impl CoreStatisticsCallback for Frontend {
        fn post(&self, stats: Statistics) -> impl Future<Output = ()> + Send {
            let frontend = self.clone();
            async move {
                let hold = frontend.hold.lock().unwrap().take();
                if let Some((posting, release)) = hold {
                    posting.notify_one();
                    release.notified().await;
                }
                frontend.posted.lock().unwrap().push(stats.latency);
            }
        }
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
            Frontend {
                posted: Arc::clone(&posted),
                hold: Arc::new(StdMutex::new(Some((
                    Arc::clone(&posting),
                    Arc::clone(&release),
                )))),
            },
            first_stop.clone(),
            false,
            Arc::default(),
            posts.clone(),
        ));
        posting.notified().await;
        first_stop.cancel();
        first.await.unwrap();

        let second_stop = CancellationToken::new();
        let second = tokio::spawn(statistics_collector(
            call_state(42),
            Frontend {
                posted: Arc::clone(&posted),
                hold: Arc::default(),
            },
            second_stop.clone(),
            false,
            Arc::default(),
            posts,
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
}
