use crate::engine::frontend_events::FrontendEvents;
use crate::types::CoreEvent;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::time::{sleep, timeout};

/// A frontend that answers nothing until it wakes up, and what it was told.
pub(super) struct SleepingFrontend {
    pub(super) events: FrontendEvents,
    told: Arc<Mutex<Vec<String>>>,
    pub(super) unanswered: Arc<AtomicUsize>,
    awake: Arc<Semaphore>,
}

impl SleepingFrontend {
    pub(super) fn new() -> Self {
        let told = Arc::new(Mutex::new(Vec::new()));
        let unanswered = Arc::new(AtomicUsize::new(0));
        let awake = Arc::new(Semaphore::new(0));
        let events = {
            let (told, unanswered) = (Arc::clone(&told), Arc::clone(&unanswered));
            let awake = Arc::clone(&awake);
            FrontendEvents::new(Arc::new(move |event| {
                told.lock().unwrap().push(match event {
                    CoreEvent::Call { call_id, state } => format!("{call_id} {state:?}"),
                    CoreEvent::Session { peer_id, status } => format!("{peer_id} {status:?}"),
                    CoreEvent::IncomingCall(call) => format!("prompt {}", call.prompt_id),
                    CoreEvent::IncomingCallClosed { prompt_id } => {
                        format!("closed {prompt_id}")
                    }
                    CoreEvent::Manager(state) => format!("{state:?}"),
                    _ => unreachable!("the tests emit nothing else"),
                });
                unanswered.fetch_add(1, SeqCst);
                let (held, awake) = (Unanswered(Arc::clone(&unanswered)), awake.clone());
                Box::pin(async move {
                    let _held = held;
                    awake.acquire().await?.forget();
                    Ok(())
                })
            }))
        };
        Self {
            events,
            told,
            unanswered,
            awake,
        }
    }

    pub(super) async fn wake_up(&self) {
        self.answer(Semaphore::MAX_PERMITS / 2, 0).await;
    }

    /// Answers up to `events`, oldest first, until `left` are unanswered.
    pub(super) async fn answer(&self, events: usize, left: usize) {
        self.awake.add_permits(events);
        let answered = async {
            while self.unanswered.load(SeqCst) > left {
                sleep(Duration::from_millis(1)).await;
            }
        };
        timeout(Duration::from_secs(5), answered).await.unwrap();
        self.events.flush_invocations().await;
    }

    pub(super) fn told(&self) -> Vec<String> {
        std::mem::take(&mut *self.told.lock().unwrap())
    }
}

/// An event the frontend has not answered, counted while the dispatcher retains it.
struct Unanswered(Arc<AtomicUsize>);

impl Drop for Unanswered {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}
