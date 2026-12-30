//! The calls into the audio driver that open and close the streams of calls. A driver can
//! take seconds over one, or never return (MS-AUDIO-20), so they run one after the other on a
//! thread of their own, where a call that hangs holds up no async worker and no second thread.

#[cfg(not(target_family = "wasm"))]
use std::cell::Cell;
#[cfg(not(target_family = "wasm"))]
use std::collections::VecDeque;
#[cfg(not(target_family = "wasm"))]
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
#[cfg(not(target_family = "wasm"))]
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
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

/// The driver did not return within the caller's limit.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Unresponsive;

/// Clones share one thread.
#[derive(Clone, Default)]
pub(crate) struct DeviceThread {
    #[cfg(not(target_family = "wasm"))]
    queue: Arc<Mutex<Queue>>,
}

#[cfg(not(target_family = "wasm"))]
impl DeviceThread {
    /// Makes `call` after the calls before it and returns its result. Gives up after
    /// `limit`, and at once if the call that runs has taken that long already. A call that
    /// has started still returns then, and its result is dropped on the thread. One that has
    /// not started is never made. A panic of `call` goes on in the caller.
    pub(crate) async fn run<T: Portable>(
        &self,
        limit: Option<Duration>,
        call: impl FnOnce() -> T + Portable,
    ) -> Result<T, Unresponsive> {
        if limit.is_some_and(|limit| self.busy_for(limit)) {
            return Err(Unresponsive);
        }
        let (done, result) = oneshot::channel();
        let mut waiter = Waiter::default();
        self.enqueue(Job {
            call: Box::new(move || _ = done.send(catch_unwind(AssertUnwindSafe(call)))),
            unawaited: Arc::clone(&waiter.gone),
        });
        let result = match limit {
            Some(limit) => timeout(limit, result).await.map_err(|_| Unresponsive)?,
            None => result.await,
        };
        waiter.answered = true;
        // The job is dropped unrun when the runtime shuts down.
        match result.map_err(|_| Unresponsive)? {
            Ok(value) => Ok(value),
            Err(panic) => resume_unwind(panic),
        }
    }

    /// Makes `job` after the calls before it, without waiting for it. On the device thread
    /// itself the job runs in place, so that what a call drops is closed within that call.
    pub(crate) fn post(&self, job: impl FnOnce() + Portable) {
        if WORKS_FOR.get() == self.address() {
            return job();
        }
        self.enqueue(Job {
            call: Box::new(job),
            unawaited: Arc::default(),
        });
    }

    /// Resolves when the streams that were dropped so far are closed, or after
    /// [`CLOSE_LIMIT`]. Behind a call that nobody waits for any more it does not wait.
    pub(crate) async fn closed(&self) {
        let (close, closed) = oneshot::channel::<()>();
        self.post(move || drop(close));
        if !self.runs_unawaited() {
            _ = timeout(CLOSE_LIMIT, closed).await;
        }
    }

    fn enqueue(&self, job: Job) {
        let mut queue = self.lock();
        queue.waiting.push_back(job);
        if std::mem::replace(&mut queue.working, true) {
            return;
        }
        drop(queue);
        // The thread ends when nothing waits. A driver that hangs keeps it, and the
        // process can still exit, which a blocking task of the runtime would prevent.
        let (thread, runtime) = (self.clone(), Handle::try_current().ok());
        let work = move || {
            // The times of this thread are compared with those of async callers.
            let _clock = runtime.as_ref().map(Handle::enter);
            thread.work();
        };
        if let Err(error) = std::thread::Builder::new()
            .name("audio-devices".to_string())
            .spawn(work)
        {
            error!(event = "device_thread_not_started", %error);
            self.work();
        }
    }

    fn work(&self) {
        WORKS_FOR.set(self.address());
        loop {
            let Job { call, unawaited } = {
                let mut queue = self.lock();
                let Some(job) = queue.waiting.pop_front() else {
                    queue.working = false;
                    break;
                };
                queue.running = Some(Running {
                    since: Instant::now(),
                    unawaited: Arc::clone(&job.unawaited),
                });
                job
            };
            // A call that nobody waits for is not made. What it holds is dropped here.
            let made = catch_unwind(AssertUnwindSafe(move || {
                if !unawaited.load(Relaxed) {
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

    fn runs_unawaited(&self) -> bool {
        let queue = self.lock();
        let running = queue.running.as_ref();
        running.is_some_and(|running| running.unawaited.load(Relaxed))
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
        _limit: Option<Duration>,
        call: impl FnOnce() -> T + Portable,
    ) -> Result<T, Unresponsive> {
        Ok(call())
    }

    pub(crate) fn post(&self, job: impl FnOnce() + Portable) {
        job();
    }

    pub(crate) async fn closed(&self) {}
}

/// A device stream that closes on the device thread when it is dropped.
pub(crate) struct DeviceStream<S: Portable> {
    stream: Option<S>,
    thread: DeviceThread,
}

impl<S: Portable> DeviceStream<S> {
    pub(crate) fn new(stream: S, thread: DeviceThread) -> Self {
        Self {
            stream: Some(stream),
            thread,
        }
    }
}

impl<S: Portable> Drop for DeviceStream<S> {
    fn drop(&mut self) {
        let stream = self.stream.take();
        self.thread.post(move || drop(stream));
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
struct Job {
    call: Box<dyn FnOnce() + Send>,
    /// Set once nobody waits for the call's result.
    unawaited: Arc<AtomicBool>,
}

/// The job that the thread makes now.
#[cfg(not(target_family = "wasm"))]
struct Running {
    since: Instant,
    unawaited: Arc<AtomicBool>,
}

/// Marks its call as unawaited when the caller stops waiting before the answer.
#[cfg(not(target_family = "wasm"))]
#[derive(Default)]
struct Waiter {
    gone: Arc<AtomicBool>,
    answered: bool,
}

#[cfg(not(target_family = "wasm"))]
impl Drop for Waiter {
    fn drop(&mut self) {
        self.gone.store(!self.answered, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;
    use std::pin::pin;
    use std::sync::mpsc::{Receiver, Sender, channel};

    const LIMIT: Duration = Duration::from_secs(10);
    const JUST_UNDER_THE_LIMIT: Duration = Duration::from_millis(9_999);
    const SOON: Duration = Duration::from_secs(5);

    /// A driver call that returns when the test lets it.
    struct Stalled {
        entered: Receiver<()>,
        release: Sender<()>,
    }

    impl Stalled {
        /// The call, and the test's hold on it.
        fn call() -> (impl FnOnce() + Send + 'static, Self) {
            let (enter, entered) = channel();
            let (release, released) = channel::<()>();
            let call = move || {
                enter.send(()).unwrap();
                _ = released.recv();
            };
            (call, Self { entered, release })
        }

        /// A thread that hangs in a call nobody waits for.
        fn thread() -> (DeviceThread, Self) {
            let thread = DeviceThread::default();
            let (call, stalled) = Self::call();
            {
                let mut asking = pin!(thread.run(Some(LIMIT), call));
                assert!(asking.as_mut().now_or_never().is_none());
                let entered = stalled.entered.recv_timeout(SOON);
                entered.expect("the call is made");
            }
            (thread, stalled)
        }

        fn release(&self) {
            self.release.send(()).unwrap();
        }
    }

    /// Tells the test on which thread it was dropped.
    struct Stream(Sender<Option<String>>);

    impl Stream {
        fn new() -> (Self, Receiver<Option<String>>) {
            let (closed, closes) = channel();
            (Self(closed), closes)
        }
    }

    impl Drop for Stream {
        fn drop(&mut self) {
            let thread = std::thread::current().name().map(str::to_string);
            _ = self.0.send(thread);
        }
    }

    fn on_the_device_thread() -> Option<String> {
        Some("audio-devices".to_string())
    }

    #[tokio::test]
    async fn calls_are_made_one_after_the_other_in_the_order_they_were_asked_for() {
        let thread = DeviceThread::default();
        let (call, stalled) = Stalled::call();
        let (made, order) = channel();
        thread.post(call);
        for number in 1..=20 {
            let made = made.clone();
            thread.post(move || made.send(number).unwrap());
        }
        stalled.entered.recv_timeout(SOON).unwrap();
        assert!(
            order.try_recv().is_err(),
            "a call overtook the one that runs"
        );

        stalled.release();
        let last = thread.run(Some(LIMIT), move || made.send(21).unwrap());

        assert_eq!(last.await, Ok(()));
        assert_eq!(order.try_iter().collect::<Vec<_>>(), Vec::from_iter(1..=21));
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_that_outlasts_its_limit_is_given_up_and_its_result_is_dropped_on_the_thread() {
        let thread = DeviceThread::default();
        let (call, stalled) = Stalled::call();
        let (stream, closes) = Stream::new();
        let asked = Instant::now();
        let mut opening = pin!(thread.run(Some(LIMIT), move || {
            call();
            stream
        }));

        assert!(timeout(JUST_UNDER_THE_LIMIT, &mut opening).await.is_err());
        assert!(opening.await.is_err());
        assert_eq!(asked.elapsed(), LIMIT);
        assert!(closes.try_recv().is_err(), "the call has not returned");

        stalled.release();
        assert_eq!(closes.recv_timeout(SOON), Ok(on_the_device_thread()));
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_without_a_limit_is_waited_for() {
        let thread = DeviceThread::default();
        let (call, stalled) = Stalled::call();
        let mut asking = pin!(thread.run(None, call));

        assert!(timeout(LIMIT * 100, &mut asking).await.is_err());
        stalled.release();
        assert_eq!(asking.await, Ok(()));
    }

    #[tokio::test]
    async fn a_call_nobody_waits_for_any_more_is_not_made() {
        let (thread, stalled) = Stalled::thread();
        let (stream, closes) = Stream::new();
        let (make, made) = channel();
        let abandoned = thread.run(Some(LIMIT), move || {
            make.send(()).unwrap();
            drop(stream);
        });
        assert!(abandoned.now_or_never().is_none());

        stalled.release();

        assert_eq!(closes.recv_timeout(SOON), Ok(on_the_device_thread()));
        assert!(made.try_recv().is_err(), "the call was made");
    }

    #[tokio::test(start_paused = true)]
    async fn a_caller_behind_a_call_that_has_outlasted_the_limit_is_told_at_once() {
        let (thread, stalled) = Stalled::thread();
        tokio::time::advance(JUST_UNDER_THE_LIMIT).await;
        let mut behind = pin!(thread.run(Some(LIMIT), || ()));
        assert!(behind.as_mut().now_or_never().is_none());

        tokio::time::advance(Duration::from_millis(1)).await;
        let late = thread.run(Some(LIMIT), || ());
        assert_eq!(late.now_or_never(), Some(Err(Unresponsive)));
        let mut unlimited = pin!(thread.run(None, || ()));
        assert!(unlimited.as_mut().now_or_never().is_none());

        stalled.release();
        assert_eq!(unlimited.await, Ok(()));
        assert_eq!(behind.now_or_never(), Some(Ok(())));
    }

    #[tokio::test]
    async fn a_panic_goes_on_in_the_caller_and_the_thread_makes_the_next_call() {
        let thread = DeviceThread::default();
        let failing = thread.run(Some(LIMIT), || panic!("the driver failed"));

        let panic = AssertUnwindSafe(failing).catch_unwind().await.unwrap_err();
        assert_eq!(panic.downcast_ref(), Some(&"the driver failed"));
        thread.post(|| panic!("the driver failed again"));
        assert_eq!(thread.run(Some(LIMIT), || 7).await, Ok(7));
    }

    #[tokio::test]
    async fn a_dropped_stream_is_closed_on_the_thread_when_closed_returns() {
        let thread = DeviceThread::default();
        // The call before a stream is often the one that opened it, which has just
        // returned.
        for _ in 0..300 {
            let (stream, closes) = Stream::new();
            let stream = thread.run(Some(LIMIT), || stream).await.unwrap();

            drop(DeviceStream::new(stream, thread.clone()));
            thread.closed().await;

            assert_eq!(closes.try_recv(), Ok(on_the_device_thread()));
        }
    }

    /// The call before can be the open of the stream's own call, which hangs.
    #[tokio::test]
    async fn a_stream_closes_behind_a_call_that_nobody_waits_for_without_holding_its_call() {
        let (thread, stalled) = Stalled::thread();
        let (stream, closes) = Stream::new();

        drop(DeviceStream::new(stream, thread.clone()));
        let closing = timeout(Duration::from_secs(1), thread.closed());

        assert!(closing.await.is_ok(), "waited for the call that hangs");
        assert!(closes.try_recv().is_err(), "the stream overtook the call");
        stalled.release();
        assert_eq!(closes.recv_timeout(SOON), Ok(on_the_device_thread()));
    }

    #[tokio::test(start_paused = true)]
    async fn a_stream_that_closes_slowly_holds_its_call_for_three_seconds() {
        struct ClosesSlowly<F: FnOnce()>(Option<F>);
        impl<F: FnOnce()> Drop for ClosesSlowly<F> {
            fn drop(&mut self) {
                self.0.take().unwrap()();
            }
        }
        let thread = DeviceThread::default();
        let (call, stalled) = Stalled::call();
        let asked = Instant::now();

        drop(DeviceStream::new(ClosesSlowly(Some(call)), thread.clone()));
        thread.closed().await;

        assert_eq!(asked.elapsed(), Duration::from_secs(3));
        stalled
            .entered
            .recv_timeout(SOON)
            .expect("the stream closes");
        stalled.release();
    }

    #[tokio::test]
    async fn what_a_call_drops_is_closed_before_the_call_returns() {
        let thread = DeviceThread::default();
        let (stream, closes) = Stream::new();
        let stream = DeviceStream::new(stream, thread.clone());

        let closed_within = thread.run(Some(LIMIT), move || {
            drop(stream);
            closes.try_recv()
        });

        assert_eq!(closed_within.await, Ok(Ok(on_the_device_thread())));
    }

    #[test]
    fn a_stream_dropped_where_no_runtime_runs_closes_on_the_thread() {
        let (stream, closes) = Stream::new();

        drop(DeviceStream::new(stream, DeviceThread::default()));

        assert_eq!(closes.recv_timeout(SOON), Ok(on_the_device_thread()));
    }
}
