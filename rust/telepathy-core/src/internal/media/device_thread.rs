//! The calls into the audio driver that open and close the streams of calls. A driver can
//! take seconds over one, or never return (MS-AUDIO-20), so they run one after the other on a
//! thread of their own, where a call that hangs holds up no async worker and no second thread.

use crate::internal::error::AudioStreamDirection;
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
        let mut waiter = Waiter::default();
        let job = Job {
            call: Box::new(move || {
                _ = start.send(());
                _ = done.send(catch_unwind(AssertUnwindSafe(call)));
            }),
            device: Some(device),
            unawaited: Arc::clone(&waiter.gone),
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
        waiter.answered = true;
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
        _ = self.enqueue(Job {
            call: Box::new(job),
            device: Some(device),
            unawaited: Arc::default(),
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
            unawaited: Arc::default(),
        });
        if closing && !self.runs_unawaited() {
            _ = timeout(CLOSE_LIMIT, closed).await;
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

    /// What a caller for `device` is told when its limit is over. The driver is busy with
    /// the call that runs.
    fn unresponsive(&self, device: AudioStreamDirection) -> Failure {
        let running = self.lock().running.as_ref().and_then(|call| call.device);
        Failure::Unresponsive(running.unwrap_or(device))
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
    unawaited: Arc<AtomicBool>,
}

/// The job that the thread makes now.
#[cfg(not(target_family = "wasm"))]
struct Running {
    since: Instant,
    device: Option<AudioStreamDirection>,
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
    use crate::internal::error::AudioStreamDirection::{Input, Output};
    use futures_util::FutureExt;
    use std::pin::pin;
    use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

    const LIMIT: Duration = Duration::from_secs(10);
    const RETURNS: Limit = Limit::Return(LIMIT);
    const STARTS: Limit = Limit::Start(LIMIT);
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

        /// A thread that hangs in a call for `device` that nobody waits for.
        fn thread(device: AudioStreamDirection) -> (DeviceThread, Self) {
            let thread = DeviceThread::default();
            let (call, stalled) = Self::call();
            {
                let mut asking = pin!(thread.run(device, RETURNS, call));
                assert!(asking.as_mut().now_or_never().is_none());
                stalled.is_entered();
            }
            (thread, stalled)
        }

        /// Waits, off the clock of the test, until the driver has the call.
        fn is_entered(&self) {
            let entered = self.entered.recv_timeout(SOON);
            entered.expect("the call is made");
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

    /// A stream whose close is a driver call of the test.
    struct ClosesSlowly<F: FnOnce()>(Option<F>);

    impl<F: FnOnce()> Drop for ClosesSlowly<F> {
        fn drop(&mut self) {
            self.0.take().unwrap()();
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
        thread.post(Output, call);
        for number in 1..=20 {
            let made = made.clone();
            thread.post(Output, move || made.send(number).unwrap());
        }
        stalled.is_entered();
        assert!(
            order.try_recv().is_err(),
            "a call overtook the one that runs"
        );

        stalled.release();
        let last = thread.run(Output, RETURNS, move || made.send(21).unwrap());

        assert_eq!(last.await, Ok(()));
        assert_eq!(order.try_iter().collect::<Vec<_>>(), Vec::from_iter(1..=21));
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_that_outlasts_its_limit_is_given_up_and_its_result_is_dropped_on_the_thread() {
        let thread = DeviceThread::default();
        let (call, stalled) = Stalled::call();
        let (stream, closes) = Stream::new();
        let asked = Instant::now();
        let mut opening = pin!(thread.run(Input, RETURNS, move || {
            call();
            stream
        }));

        assert!(timeout(JUST_UNDER_THE_LIMIT, &mut opening).await.is_err());
        assert_eq!(opening.await.err(), Some(Failure::Unresponsive(Input)));
        assert_eq!(asked.elapsed(), LIMIT);
        assert!(closes.try_recv().is_err(), "the call has not returned");

        stalled.release();
        assert_eq!(closes.recv_timeout(SOON), Ok(on_the_device_thread()));
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_whose_limit_ends_with_its_start_is_waited_for_while_it_runs() {
        let thread = DeviceThread::default();
        let (call, stalled) = Stalled::call();
        let mut asking = pin!(thread.run(Input, STARTS, call));
        assert!(asking.as_mut().now_or_never().is_none());
        stalled.is_entered();

        assert!(timeout(LIMIT * 100, &mut asking).await.is_err());
        stalled.release();
        assert_eq!(asking.await, Ok(()));
    }

    #[tokio::test]
    async fn a_call_nobody_waits_for_any_more_is_not_made() {
        let (thread, stalled) = Stalled::thread(Output);
        let (stream, closes) = Stream::new();
        let (make, made) = channel();
        let abandoned = thread.run(Input, RETURNS, move || {
            make.send(()).unwrap();
            drop(stream);
        });
        assert!(abandoned.now_or_never().is_none());

        stalled.release();

        assert_eq!(closes.recv_timeout(SOON), Ok(on_the_device_thread()));
        assert!(made.try_recv().is_err(), "the call was made");
    }

    /// The driver hangs in the speaker's call, so that is the device a microphone's caller
    /// hears of.
    #[tokio::test(start_paused = true)]
    async fn a_caller_behind_a_call_that_has_outlasted_the_limit_is_told_at_once() {
        let (thread, stalled) = Stalled::thread(Output);
        tokio::time::advance(JUST_UNDER_THE_LIMIT).await;
        let mut behind = pin!(thread.run(Input, RETURNS, || ()));
        assert!(behind.as_mut().now_or_never().is_none());

        tokio::time::advance(Duration::from_millis(1)).await;
        for limit in [RETURNS, STARTS] {
            let late = thread.run(Input, limit, || ());
            let told = late.now_or_never();
            assert_eq!(told, Some(Err(Failure::Unresponsive(Output))), "{limit:?}");
        }

        let (make, made) = channel();
        thread.post(Input, move || make.send(()).unwrap());
        stalled.release();
        made.recv_timeout(SOON).expect("the calls behind are made");
        assert_eq!(behind.now_or_never(), Some(Ok(())));
    }

    #[tokio::test(start_paused = true)]
    async fn a_caller_whose_limit_ends_behind_another_call_is_told_the_device_of_that_call() {
        for limit in [RETURNS, STARTS] {
            let (thread, stalled) = Stalled::thread(Output);
            let asked = Instant::now();
            let (make, made) = channel();
            let behind = thread.run(Input, limit, move || make.send(()).unwrap());

            let told = behind.await;
            assert_eq!(told, Err(Failure::Unresponsive(Output)), "{limit:?}");
            assert_eq!(asked.elapsed(), LIMIT, "{limit:?}");
            stalled.release();
            let unmade = made.recv_timeout(SOON);
            unmade.expect_err("the call was made after its caller gave up");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_caller_behind_a_stream_that_does_not_close_is_told_the_device_of_that_stream() {
        let thread = DeviceThread::default();
        let (call, stalled) = Stalled::call();
        drop(DeviceStream::new(
            ClosesSlowly(Some(call)),
            Output,
            thread.clone(),
        ));
        stalled.is_entered();
        tokio::time::advance(LIMIT).await;

        let behind = thread.run(Input, RETURNS, || ());

        let told = behind.now_or_never();
        assert_eq!(told, Some(Err(Failure::Unresponsive(Output))));
        stalled.release();
    }

    #[tokio::test]
    async fn a_panic_goes_on_in_the_caller_and_the_thread_makes_the_next_call() {
        let thread = DeviceThread::default();
        let failing = thread.run(Output, RETURNS, || panic!("the driver failed"));

        let panic = AssertUnwindSafe(failing).catch_unwind().await.unwrap_err();
        assert_eq!(panic.downcast_ref(), Some(&"the driver failed"));
        thread.post(Output, || panic!("the driver failed again"));
        assert_eq!(thread.run(Output, RETURNS, || 7).await, Ok(7));
    }

    #[tokio::test]
    async fn a_dropped_stream_is_closed_on_the_thread_when_closed_returns() {
        let thread = DeviceThread::default();
        // The call before a stream is often the one that opened it, which has just
        // returned.
        for _ in 0..300 {
            let (stream, closes) = Stream::new();
            let stream = thread.run(Output, RETURNS, || stream).await.unwrap();

            drop(DeviceStream::new(stream, Output, thread.clone()));
            thread.closed().await;

            assert_eq!(closes.try_recv(), Ok(on_the_device_thread()));
        }
    }

    /// The call before can be the open of the stream's own call, which hangs.
    #[tokio::test]
    async fn a_stream_closes_behind_a_call_that_nobody_waits_for_without_holding_its_call() {
        let (thread, stalled) = Stalled::thread(Output);
        let (stream, closes) = Stream::new();

        drop(DeviceStream::new(stream, Input, thread.clone()));
        let closing = timeout(Duration::from_secs(1), thread.closed());

        assert!(closing.await.is_ok(), "waited for the call that hangs");
        assert!(closes.try_recv().is_err(), "the stream overtook the call");
        stalled.release();
        assert_eq!(closes.recv_timeout(SOON), Ok(on_the_device_thread()));
    }

    #[tokio::test(start_paused = true)]
    async fn a_stream_that_closes_slowly_holds_its_call_for_three_seconds() {
        let thread = DeviceThread::default();
        let (call, stalled) = Stalled::call();
        let asked = Instant::now();

        drop(DeviceStream::new(
            ClosesSlowly(Some(call)),
            Output,
            thread.clone(),
        ));
        thread.closed().await;

        assert_eq!(asked.elapsed(), Duration::from_secs(3));
        stalled.is_entered();
        stalled.release();
    }

    #[tokio::test]
    async fn what_a_call_drops_is_closed_before_the_call_returns() {
        let thread = DeviceThread::default();
        let (stream, closes) = Stream::new();
        let stream = DeviceStream::new(stream, Output, thread.clone());

        let closed_within = thread.run(Output, RETURNS, move || {
            drop(stream);
            closes.try_recv()
        });

        assert_eq!(closed_within.await, Ok(Ok(on_the_device_thread())));
    }

    #[test]
    fn a_stream_dropped_where_no_runtime_runs_closes_on_the_thread() {
        let (stream, closes) = Stream::new();

        drop(DeviceStream::new(stream, Output, DeviceThread::default()));

        assert_eq!(closes.recv_timeout(SOON), Ok(on_the_device_thread()));
    }

    /// Runs its checks in a second process of this test, which can start no thread because
    /// each one asks for a stack that no address space holds.
    #[cfg(target_os = "linux")]
    #[tokio::test(start_paused = true)]
    async fn without_a_thread_no_call_is_made_and_no_stream_closes_on_the_caller() {
        const NO_THREADS: &str = "TELEPATHY_TEST_WITHOUT_THREADS";
        const CHECKED: i32 = 77;
        if std::env::var_os(NO_THREADS).is_none() {
            let module = module_path!().split_once("::").unwrap().1;
            let test = "without_a_thread_no_call_is_made_and_no_stream_closes_on_the_caller";
            let checks = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &format!("{module}::{test}"), "--test-threads=1"])
                .env(NO_THREADS, "1")
                .env("RUST_MIN_STACK", (1_u64 << 50).to_string())
                .output()
                .unwrap();
            let report = String::from_utf8_lossy(&checks.stdout);
            assert_eq!(checks.status.code(), Some(CHECKED), "{report}");
            return;
        }
        let thread = DeviceThread::default();
        let (stream, closes) = Stream::new();
        let (make, made) = channel();
        let asked = Instant::now();

        // The second caller finds the queue as the first one did.
        for _ in 0..2 {
            let make = make.clone();
            let call = thread.run(Output, RETURNS, move || make.send(()).unwrap());
            assert_eq!(call.await, Err(Failure::NoThread));
        }
        drop(make);
        drop(DeviceStream::new(stream, Input, thread.clone()));
        thread.closed().await;
        assert_eq!(asked.elapsed(), Duration::ZERO, "waited for no thread");
        drop(thread);

        // A call that was made answers, and one that was dropped hangs up.
        assert_eq!(made.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(closes.try_recv(), Err(TryRecvError::Empty));
        std::process::exit(CHECKED);
    }
}
