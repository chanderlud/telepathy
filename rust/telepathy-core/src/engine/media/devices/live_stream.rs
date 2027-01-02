use super::stream_reporter::{Staging, StreamReporter};
use super::thread::{DeviceStream, DeviceThread, Limit, Portable};
use super::{Result, device_failure};
use crate::engine::error::{AudioStreamDirection, AudioStreamError};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
#[cfg(not(target_family = "wasm"))]
use std::time::Duration;
use std::time::Instant;
use tokio::sync::Notify;
use tokio::sync::mpsc::UnboundedSender;
#[cfg(not(target_family = "wasm"))]
use tracing::{info, warn};

/// How often in a row a stream is opened again before its call ends.
#[cfg(not(target_family = "wasm"))]
const REOPEN_LIMIT: u32 = 5;

/// The system can be without any device for a moment after one has gone.
#[cfg(not(target_family = "wasm"))]
const RETRY_PAUSE: Duration = Duration::from_millis(200);

/// A stream that ran for this long has recovered, and gets all its attempts again.
#[cfg(not(target_family = "wasm"))]
const RECOVERED_AFTER: Duration = Duration::from_secs(5);

type Open<S> =
    Box<dyn FnMut(StreamReporter) -> std::result::Result<S, telepathy_audio::Error> + Send>;

/// The microphone or a speaker of a call. It is opened again when the system invalidates
/// its stream, as iOS does when a headset disconnects. Dropping it closes the stream on the
/// device thread, and what the stream still reports reaches nobody.
pub(super) struct LiveStream<S: Portable> {
    device: Arc<Device<S>>,
    /// Drops the last use of the device on the device thread.
    _closing: DeviceStream<Arc<Device<S>>>,
}

impl<S: Portable> LiveStream<S> {
    /// `open` runs on the device thread, once for each time the stream is opened.
    pub(super) fn new(
        direction: AudioStreamDirection,
        thread: DeviceThread,
        errors: UnboundedSender<AudioStreamError>,
        end_call: Arc<Notify>,
        staging: Option<Staging>,
        open: Open<S>,
    ) -> Self {
        let device = Arc::new(Device {
            direction,
            thread: thread.clone(),
            errors,
            end_call,
            staging,
            use_of: Mutex::default(),
            opened: Mutex::new(Opened {
                open,
                stream: None,
                reopened: 0,
                reopened_at: None,
            }),
        });
        Self {
            _closing: DeviceStream::new(Arc::clone(&device), direction, thread),
            device,
        }
    }

    pub(super) async fn open(&self, limit: Limit) -> Result<()> {
        let device = Arc::clone(&self.device);
        let opening = self
            .device
            .thread
            .run(self.device.direction, limit, move || device.open());
        opening.await.map_err(device_failure)??;
        Ok(())
    }
}

impl<S: Portable> Drop for LiveStream<S> {
    fn drop(&mut self) {
        let mut use_of = lock(&self.device.use_of);
        use_of.ended = true;
        use_of.stream_retired.store(true, Relaxed);
    }
}

struct Device<S: Portable> {
    direction: AudioStreamDirection,
    thread: DeviceThread,
    errors: UnboundedSender<AudioStreamError>,
    end_call: Arc<Notify>,
    staging: Option<Staging>,
    use_of: Mutex<Use>,
    /// Locked while the driver works, so only the device thread may take it.
    opened: Mutex<Opened<S>>,
}

impl<S: Portable> Device<S> {
    fn open(self: &Arc<Self>) -> std::result::Result<(), telepathy_audio::Error> {
        let mut opened = lock(&self.opened);
        if let Some(reporter) = self.next_reporter() {
            opened.stream = Some((opened.open)(reporter)?);
        }
        Ok(())
    }

    #[cfg(not(target_family = "wasm"))]
    fn reopen(self: &Arc<Self>, invalidated: &Arc<AtomicBool>) {
        // A failed open can queue an invalidation before the next attempt succeeds.
        if !Arc::ptr_eq(&lock(&self.use_of).stream_retired, invalidated) {
            return;
        }
        let mut opened = lock(&self.opened);
        // Some drivers open a device only once at a time.
        opened.stream = None;
        let recovered = |at: Instant| at.elapsed() >= RECOVERED_AFTER;
        if opened.reopened_at.is_some_and(recovered) {
            opened.reopened = 0;
        }
        let mut failure = "the stream was invalidated again and again".to_string();
        while let Some(reporter) = self.next_reporter() {
            if opened.reopened == REOPEN_LIMIT {
                reporter.report(failure);
                return;
            }
            opened.reopened += 1;
            match (opened.open)(reporter) {
                Ok(stream) => {
                    opened.stream = Some(stream);
                    opened.reopened_at = Some(Instant::now());
                    info!(direction = ?self.direction, "audio_stream_reopened");
                    return;
                }
                Err(error) => {
                    lock(&self.use_of).stream_retired.store(true, Relaxed);
                    warn!(direction = ?self.direction, %error, "audio_stream_reopen_failed");
                    failure = error.to_string();
                    std::thread::sleep(RETRY_PAUSE);
                }
            }
        }
    }

    /// The reporter for the next stream, or none once the call is done with the device.
    fn next_reporter(self: &Arc<Self>) -> Option<StreamReporter> {
        let mut use_of = lock(&self.use_of);
        if use_of.ended {
            return None;
        }
        use_of.stream_retired = Arc::default();
        Some(StreamReporter::new(
            self.direction,
            Arc::clone(&use_of.stream_retired),
            self.errors.clone(),
            Arc::clone(&self.end_call),
            self.staging.clone(),
            #[cfg(not(target_family = "wasm"))]
            self.reopen_later(Arc::clone(&use_of.stream_retired)),
        ))
    }

    /// What a stream calls when it is invalid. Its own callback cannot close it, so the
    /// device thread does that afterwards.
    #[cfg(not(target_family = "wasm"))]
    fn reopen_later(self: &Arc<Self>, retired: Arc<AtomicBool>) -> Arc<dyn Fn() + Send + Sync> {
        let device = Arc::downgrade(self);
        Arc::new(move || {
            if let Some(device) = device.upgrade() {
                let thread = device.thread.clone();
                let retired = Arc::clone(&retired);
                thread.queue(device.direction, move || device.reopen(&retired));
            }
        })
    }
}

/// Whether the call still uses the device, and through which stream.
#[derive(Default)]
struct Use {
    ended: bool,
    stream_retired: Arc<AtomicBool>,
}

#[cfg_attr(target_family = "wasm", expect(dead_code))]
struct Opened<S> {
    open: Open<S>,
    stream: Option<S>,
    /// Counts the attempts since the stream last recovered.
    reopened: u32,
    reopened_at: Option<Instant>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
