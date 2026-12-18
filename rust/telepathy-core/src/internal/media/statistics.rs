use crate::internal::callbacks::CoreStatisticsCallback;
use crate::internal::media::StatisticsCollectorState;
use crate::internal::runtime::spawn_task;
use crate::overlay::{CONNECTED, LATENCY, LOSS};
use crate::types::Statistics;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;
use tokio::select;
use tokio::sync::watch;
#[cfg(not(target_family = "wasm"))]
use tokio::time::interval;
use tokio_util::sync::CancellationToken;
use tracing::debug;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::interval;

/// Collects statistics from throughout the application, processes them, and provides them to the frontend
///
/// Statistics are a level, so the collector publishes each sample to a slot that
/// one forwarder task posts to the frontend. A frontend that stops answering
/// `post` makes the forwarder skip stale samples; it never holds the collector,
/// which the call's teardown joins.
pub(crate) async fn statistics_collector<C: CoreStatisticsCallback + Send + Sync + 'static>(
    state: StatisticsCollectorState,
    callback: C,
    cancel: CancellationToken,
    efficient: bool,
    statistics_paused: Arc<AtomicBool>,
) {
    let (samples, latest) = watch::channel(Statistics::default());
    spawn_task(forward_statistics(latest, callback));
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
/// and its final sample was posted.
async fn forward_statistics<C: CoreStatisticsCallback>(
    mut latest: watch::Receiver<Statistics>,
    callback: C,
) {
    // `changed` still reports a sample sent just before the collector dropped
    // its sender, so the final zeroed sample is posted.
    while latest.changed().await.is_ok() {
        let sample = latest.borrow_and_update().clone();
        callback.post(sample).await;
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
