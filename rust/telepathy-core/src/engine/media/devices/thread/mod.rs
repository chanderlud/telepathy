//! The calls into the audio driver that open and close the streams of calls. A driver can
//! take seconds over one, or never return (MS-AUDIO-20), so they run one after the other on a
//! thread of their own, where a call that hangs holds up no async worker and no second thread.

use crate::engine::error::AudioStreamDirection;
#[cfg(not(target_family = "wasm"))]
use std::cell::Cell;
#[cfg(not(target_family = "wasm"))]
use std::collections::VecDeque;
#[cfg(not(target_family = "wasm"))]
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
#[cfg(not(target_family = "wasm"))]
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
#[cfg(not(target_family = "wasm"))]
use tokio::runtime::Handle;
#[cfg(not(target_family = "wasm"))]
use tokio::sync::oneshot;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, timeout};
#[cfg(not(target_family = "wasm"))]
use tokio_util::sync::CancellationToken;
#[cfg(not(target_family = "wasm"))]
use tracing::error;

/// How long streams that close may hold up the end of their call, which `end_call` awaits
/// for five seconds. They go on closing after it, and the next stream opens behind them.
#[cfg(not(target_family = "wasm"))]
const CLOSE_LIMIT: Duration = Duration::from_secs(3);

#[cfg(not(target_family = "wasm"))]
thread_local! {
    /// The queue that this thread takes jobs from, as an address.
    static WORKS_FOR: Cell<usize> = const { Cell::new(0) };
}

/// What can go to the device thread. The browser has no such thread and makes the call in
/// place, so nothing has to be `Send` there.
#[cfg(not(target_family = "wasm"))]
pub(crate) trait Portable: Send + 'static {}

#[cfg(not(target_family = "wasm"))]
impl<T: Send + 'static> Portable for T {}

#[cfg(target_family = "wasm")]
pub(crate) trait Portable: 'static {}

#[cfg(target_family = "wasm")]
impl<T: 'static> Portable for T {}

/// How long a caller waits for its call into the driver, counted from its request.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(target_family = "wasm", expect(dead_code))]
pub(crate) enum Limit {
    /// Until the call returns.
    Return(Duration),
    /// Until the call starts, for a call during which the system asks the user.
    Start(Duration),
}

#[cfg(not(target_family = "wasm"))]
impl Limit {
    fn duration(self) -> Duration {
        match self {
            Self::Return(limit) | Self::Start(limit) => limit,
        }
    }
}

/// Why a caller has no result of its call into the driver.
#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(target_family = "wasm", expect(dead_code))]
pub(crate) enum Failure {
    /// The driver did not return within the caller's limit. The device is the one of the
    /// call that ran then, which can be a call before the caller's own.
    Unresponsive(AudioStreamDirection),
    /// No thread could be started. The call is never made.
    NoThread,
}

/// Clones share one thread.
#[derive(Clone, Default)]
pub(crate) struct DeviceThread {
    #[cfg(not(target_family = "wasm"))]
    queue: Arc<Mutex<Queue>>,
}

#[cfg(not(target_family = "wasm"))]
impl DeviceThread {
    /// Makes `call`, which is for `device`, after the calls before it and returns its
    /// result. Gives up after `limit`, and at once if the call that runs has taken that long
    /// already. A call that has started still returns then, and its result is dropped on
    /// the thread. One that has not started is never made. A panic of `call` goes on in the
    /// caller.
    pub(crate) async fn run<T: Portable>(
        &self,
        device: AudioStreamDirection,
        limit: Limit,
        call: impl FnOnce() -> T + Portable,
    ) -> Result<T, Failure> {
        if self.busy_for(limit.duration()) {
            return Err(self.unresponsive(device));
        }
        let (start, started) = oneshot::channel();
        let (done, result) = oneshot::channel();
        let unawaited = CancellationToken::new();
        let waiter = unawaited.clone().drop_guard();
        let job = Job {
            call: Box::new(move || {
                _ = start.send(());
                _ = done.send(catch_unwind(AssertUnwindSafe(call)));
            }),
            device: Some(device),
            unawaited: Some(unawaited),
        };
        if !self.enqueue(job) {
            return Err(Failure::NoThread);
        }
        let result = match limit {
            Limit::Return(limit) => timeout(limit, result).await,
            // A job that is dropped unrun ends both waits.
            Limit::Start(limit) => match timeout(limit, started).await {
                Ok(_) => Ok(result.await),
                Err(late) => Err(late),
            },
        };
        let result = result.map_err(|_| self.unresponsive(device))?;
        waiter.disarm();
        // The job is dropped unrun when the runtime shuts down.
        match result.map_err(|_| Failure::Unresponsive(device))? {
            Ok(value) => Ok(value),
            Err(panic) => resume_unwind(panic),
        }
    }

    /// Makes `job`, which is for `device`, after the calls before it, without waiting for
    /// it. On the device thread itself the job runs in place, so that what a call drops is
    /// closed within that call.
    pub(crate) fn post(&self, device: AudioStreamDirection, job: impl FnOnce() + Portable) {
        if WORKS_FOR.get() == self.address() {
            return job();
        }
        self.queue(device, job);
    }

    /// Like [`Self::post`], but never in place, for a job that must not run inside the
    /// driver's own callback.
    pub(crate) fn queue(&self, device: AudioStreamDirection, job: impl FnOnce() + Portable) {
        _ = self.enqueue(Job {
            call: Box::new(job),
            device: Some(device),
            unawaited: None,
        });
    }

    /// Resolves when the streams that were dropped so far are closed, or after
    /// [`CLOSE_LIMIT`]. It does not wait behind a call that nobody waits for any more, or
    /// when no thread closes them.
    pub(crate) async fn closed(&self) {
        let (close, closed) = oneshot::channel::<()>();
        let closing = self.enqueue(Job {
            call: Box::new(move || drop(close)),
            device: None,
            unawaited: None,
        });
        if closing {
            // A device switch runs on the settings task, which may hear this
            // hang-up only after teardown has already started waiting.
            let abandoned = self
                .lock()
                .running
                .as_ref()
                .and_then(|job| job.unawaited.clone());
            if let Some(abandoned) = abandoned {
                tokio::select! {
                    _ = abandoned.cancelled() => {}
                    _ = timeout(CLOSE_LIMIT, closed) => {}
                }
            } else {
                _ = timeout(CLOSE_LIMIT, closed).await;
            }
        }
    }

    /// Queues `job` and returns whether a thread makes the queued calls. When none could
    /// be started, the job waits for the thread of a later one, because this caller must
    /// neither make a driver call nor drop what one holds.
    fn enqueue(&self, job: Job) -> bool {
        let mut queue = self.lock();
        queue.waiting.push_back(job);
        if queue.working {
            return true;
        }
        // The thread ends when nothing waits. A driver that hangs keeps it, and the
        // process can still exit, which a blocking task of the runtime would prevent.
        let (thread, runtime) = (self.clone(), Handle::try_current().ok());
        let work = move || {
            // The times of this thread are compared with those of async callers.
            let _clock = runtime.as_ref().map(Handle::enter);
            thread.work();
        };
        // The new thread takes its first job when this lock is released.
        let started = std::thread::Builder::new()
            .name("audio-devices".to_string())
            .spawn(work);
        if let Err(error) = &started {
            error!(event = "device_thread_not_started", %error);
        }
        queue.working = started.is_ok();
        queue.working
    }

    fn work(&self) {
        WORKS_FOR.set(self.address());
        loop {
            let Job {
                call, unawaited, ..
            } = {
                let mut queue = self.lock();
                let Some(job) = queue.waiting.pop_front() else {
                    queue.working = false;
                    break;
                };
                queue.running = Some(Running {
                    since: Instant::now(),
                    device: job.device,
                    unawaited: job.unawaited.clone(),
                });
                job
            };
            // A call that nobody waits for is not made. What it holds is dropped here.
            let made = catch_unwind(AssertUnwindSafe(move || {
                if !unawaited.is_some_and(|token| token.is_cancelled()) {
                    call();
                }
            }));
            // Jobs wait behind this one, and nothing else would make them.
            if made.is_err() {
                error!(event = "device_thread_job_panicked");
            }
            self.lock().running = None;
        }
        WORKS_FOR.set(0);
    }

    fn busy_for(&self, limit: Duration) -> bool {
        let since = self.lock().running.as_ref().map(|running| running.since);
        since.is_some_and(|since| since.elapsed() >= limit)
    }

    /// What a caller for `device` is told when its limit is over. The driver is busy with
    /// the call that runs.
    fn unresponsive(&self, device: AudioStreamDirection) -> Failure {
        let running = self.lock().running.as_ref().and_then(|call| call.device);
        Failure::Unresponsive(running.unwrap_or(device))
    }

    fn address(&self) -> usize {
        Arc::as_ptr(&self.queue) as usize
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(target_family = "wasm")]
impl DeviceThread {
    pub(crate) async fn run<T: Portable>(
        &self,
        _device: AudioStreamDirection,
        _limit: Limit,
        call: impl FnOnce() -> T + Portable,
    ) -> Result<T, Failure> {
        Ok(call())
    }

    pub(crate) fn post(&self, _device: AudioStreamDirection, job: impl FnOnce() + Portable) {
        job();
    }

    pub(crate) async fn closed(&self) {}
}

/// A device stream that closes on the device thread when it is dropped.
pub(crate) struct DeviceStream<S: Portable> {
    stream: Option<S>,
    device: AudioStreamDirection,
    thread: DeviceThread,
}

impl<S: Portable> DeviceStream<S> {
    pub(crate) fn new(stream: S, device: AudioStreamDirection, thread: DeviceThread) -> Self {
        Self {
            stream: Some(stream),
            device,
            thread,
        }
    }
}

impl<S: Portable> Drop for DeviceStream<S> {
    fn drop(&mut self) {
        let stream = self.stream.take();
        self.thread.post(self.device, move || drop(stream));
    }
}

#[cfg(not(target_family = "wasm"))]
#[derive(Default)]
struct Queue {
    waiting: VecDeque<Job>,
    /// Whether a thread takes jobs from `waiting`.
    working: bool,
    running: Option<Running>,
}

#[cfg(not(target_family = "wasm"))]
impl Drop for Queue {
    fn drop(&mut self) {
        // Jobs are left only when no thread could be started for them. What they hold
        // belongs to the driver, so it stays open instead of closing on this thread.
        std::mem::forget(std::mem::take(&mut self.waiting));
    }
}

#[cfg(not(target_family = "wasm"))]
struct Job {
    call: Box<dyn FnOnce() + Send>,
    /// The device the call is for. The marker of [`DeviceThread::closed`] has none.
    device: Option<AudioStreamDirection>,
    /// Set once nobody waits for the call's result.
    unawaited: Option<CancellationToken>,
}

/// The job that the thread makes now.
#[cfg(not(target_family = "wasm"))]
struct Running {
    since: Instant,
    device: Option<AudioStreamDirection>,
    unawaited: Option<CancellationToken>,
}

#[cfg(test)]
mod tests;
