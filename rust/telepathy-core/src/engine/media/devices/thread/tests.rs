use super::*;
use crate::engine::error::AudioStreamDirection::{Input, Output};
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

#[tokio::test]
async fn teardown_stops_waiting_when_a_concurrent_switch_gives_up_the_driver() {
    let thread = DeviceThread::default();
    let (call, stalled) = Stalled::call();
    let mut switching = Box::pin(thread.run(Output, RETURNS, call));
    assert!(switching.as_mut().now_or_never().is_none());
    stalled.is_entered();
    let mut closing = pin!(thread.closed());
    assert!(closing.as_mut().now_or_never().is_none());
    drop(switching);
    assert!(closing.now_or_never().is_some());
    stalled.release();
}
