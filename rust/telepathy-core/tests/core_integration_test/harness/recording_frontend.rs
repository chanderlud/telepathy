use super::{EventLog, Gate};
use crate::harness::call_states::wait_for_counter;
use crate::harness::client::RecordingTelepathyHandle;
use iroh::PublicKey;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use telepathy_core::engine::frontend_events::{EventAnswer, EventHandler};
use telepathy_core::types::{
    CallState, CoreEvent, IncomingCall, ManagerState, ReceivedChat, SessionStatus, Statistics,
    VideoLifecycleEvent,
};
use tokio::sync::{Notify, watch};
use tracing::info;

type Answerer = Box<dyn Fn(u32, bool) -> bool + Send + Sync>;

pub(crate) type Observed = Pin<Box<dyn Future<Output = ()> + Send>>;

pub(crate) type Observe<A> = Arc<dyn Fn(A) -> Observed + Send + Sync>;

#[derive(Clone)]
pub(crate) struct SessionStatusProbe {
    statuses: Arc<Mutex<HashMap<Vec<u8>, SessionStatus>>>,
    connected_counts: Arc<Mutex<HashMap<Vec<u8>, usize>>>,
    /// Connecting statuses per peer: each outbound dial reports one before it connects.
    connecting_counts: Arc<Mutex<HashMap<Vec<u8>, usize>>>,
    changed: Arc<Notify>,
    park_connecting: Arc<AtomicBool>,
    connecting_released: watch::Sender<bool>,
}

impl Default for SessionStatusProbe {
    fn default() -> Self {
        let (connecting_released, _) = watch::channel(false);
        Self {
            statuses: Arc::default(),
            connected_counts: Arc::default(),
            connecting_counts: Arc::default(),
            changed: Arc::new(Notify::new()),
            park_connecting: Arc::new(AtomicBool::new(false)),
            connecting_released,
        }
    }
}

impl SessionStatusProbe {
    /// The status the frontend heard last for the peer.
    pub(crate) fn status(&self, peer_id: &[u8]) -> Option<SessionStatus> {
        self.statuses.lock().unwrap().get(peer_id).cloned()
    }

    pub(crate) fn connected_count(&self, peer_id: &[u8]) -> usize {
        self.connected_counts
            .lock()
            .unwrap()
            .get(peer_id)
            .copied()
            .unwrap_or_default()
    }

    pub(crate) fn connecting_count(&self, peer_id: &[u8]) -> usize {
        self.connecting_counts
            .lock()
            .unwrap()
            .get(peer_id)
            .copied()
            .unwrap_or_default()
    }

    /// `Connected` comes from the connection monitor's first one-second tick, so it trails
    /// the session being installed.
    pub(crate) async fn wait_for_connected_count(
        &self,
        peer_id: &[u8],
        expected: usize,
        within: Duration,
    ) -> usize {
        let wait = async {
            loop {
                let changed = self.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if self.connected_count(peer_id) >= expected {
                    return;
                }
                changed.await;
            }
        };
        let _ = tokio::time::timeout(within, wait).await;
        self.connected_count(peer_id)
    }

    fn record(&self, peer_id: &[u8], status: SessionStatus) -> bool {
        let is_connecting = matches!(status, SessionStatus::Connecting);
        if is_connecting {
            *self
                .connecting_counts
                .lock()
                .unwrap()
                .entry(peer_id.to_vec())
                .or_default() += 1;
        }
        if matches!(status, SessionStatus::Connected { .. }) {
            *self
                .connected_counts
                .lock()
                .unwrap()
                .entry(peer_id.to_vec())
                .or_default() += 1;
        }
        self.statuses
            .lock()
            .unwrap()
            .insert(peer_id.to_vec(), status);
        self.changed.notify_waiters();
        is_connecting && self.park_connecting.load(Relaxed)
    }

    pub(crate) fn park_connecting(&self) {
        self.park_connecting.store(true, Relaxed);
        // `send` would drop the value while no callback has subscribed.
        self.connecting_released.send_replace(true);
    }

    pub(crate) fn release_connecting(&self) {
        self.park_connecting.store(false, Relaxed);
        self.connecting_released.send_replace(false);
    }

    async fn wait_for_connecting_release(&self) {
        let mut released = self.connecting_released.subscribe();
        loop {
            if !self.park_connecting.load(Relaxed) || !*released.borrow() {
                return;
            }
            if released.changed().await.is_err() {
                return;
            }
        }
    }

    pub(crate) async fn wait_for(&self, peer_id: &[u8], expected: SessionStatus) {
        let wait = async {
            loop {
                let changed = self.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if let Some(status) = self.statuses.lock().unwrap().get(peer_id)
                    && std::mem::discriminant(status) == std::mem::discriminant(&expected)
                {
                    return;
                }
                changed.await;
            }
        };
        if tokio::time::timeout(Duration::from_secs(60), wait)
            .await
            .is_err()
        {
            let observed = self.statuses.lock().unwrap().get(peer_id).cloned();
            panic!(
                "timed out waiting for {expected:?} session status for {peer_id:?}, got {observed:?}"
            );
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct PendingAcceptProbe {
    pub(crate) opened: Arc<AtomicUsize>,
    pub(crate) cancelled: Arc<AtomicUsize>,
    pub(crate) accepted: Arc<AtomicUsize>,
    pub(crate) opened_notify: Arc<Notify>,
    pub(crate) cancelled_notify: Arc<Notify>,
    pub(crate) accepted_notify: Arc<Notify>,
    /// The prompt the core opened last.
    pub(crate) latest: Arc<AtomicU32>,
    /// The ringtone that prompt came with.
    pub(crate) latest_ringtone: Arc<Mutex<Option<Vec<u8>>>>,
    /// Answers requested before any prompt was open; the next prompt takes one.
    deferred: Arc<AtomicUsize>,
    answers: PromptAnswers,
}

impl PendingAcceptProbe {
    pub(crate) async fn wait_opened(&self) {
        wait_for_counter(&self.opened, &self.opened_notify, 1, "accept prompt opened").await;
    }

    pub(crate) async fn wait_opened_count(&self, expected: usize) {
        wait_for_counter(
            &self.opened,
            &self.opened_notify,
            expected,
            "accept prompt opened",
        )
        .await;
    }

    pub(crate) async fn wait_cancelled(&self) {
        wait_for_counter(
            &self.cancelled,
            &self.cancelled_notify,
            1,
            "accept prompt cancelled",
        )
        .await;
    }

    pub(crate) async fn wait_cancelled_count(&self, expected: usize) {
        wait_for_counter(
            &self.cancelled,
            &self.cancelled_notify,
            expected,
            "accept prompt cancelled",
        )
        .await;
    }

    fn opened(&self, prompt_id: u32) {
        self.latest.store(prompt_id, Relaxed);
        let deferred = self
            .deferred
            .try_update(Relaxed, Relaxed, |waiting| waiting.checked_sub(1));
        if deferred.is_ok() {
            self.answered(prompt_id, true);
        }
        self.opened.fetch_add(1, Relaxed);
        self.opened_notify.notify_waiters();
    }

    /// The core closed a prompt the user had not answered.
    fn closed(&self, prompt_id: u32) {
        if self.latest.load(Relaxed) == prompt_id {
            self.cancelled.fetch_add(1, Relaxed);
            self.cancelled_notify.notify_waiters();
        }
    }

    fn answered(&self, prompt_id: u32, accept: bool) -> bool {
        if !self.answers.answer(prompt_id, accept) {
            return false;
        }
        self.accepted.fetch_add(1, Relaxed);
        self.accepted_notify.notify_waiters();
        true
    }

    /// An accept before any prompt is open applies to the next one, so calling this
    /// before `wait_opened` is safe.
    pub(crate) fn accept(&self) {
        if !self.answered(self.latest.load(Relaxed), true) {
            self.deferred.fetch_add(1, Relaxed);
        }
    }

    pub(crate) async fn wait_accepted(&self) {
        wait_for_counter(
            &self.accepted,
            &self.accepted_notify,
            1,
            "accept prompt accepted",
        )
        .await;
    }
}

#[derive(Clone, Default)]
pub(crate) struct PromptAnswers(Arc<Mutex<Option<Answerer>>>);

impl PromptAnswers {
    /// Until this is called, every answer is refused.
    pub(crate) fn bind<H>(&self, handle: &Arc<RecordingTelepathyHandle<H>>)
    where
        H: AudioHost + Send + Sync + Clone + 'static,
    {
        let handle = Arc::downgrade(handle);
        *self.0.lock().unwrap() = Some(Box::new(move |prompt_id, accept| {
            handle
                .upgrade()
                .is_some_and(|handle| handle.answer_call(prompt_id, accept))
        }));
    }

    fn answer(&self, prompt_id: u32, accept: bool) -> bool {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|answer| answer(prompt_id, accept))
    }
}

/// How many manager lifetimes the recorder accepts. `RevisionCycles` counts those that
/// changes of the desired runtime cause.
#[derive(Debug, Clone, Default)]
pub(crate) enum ManagerLifecycle {
    #[default]
    Single,
    RevisionCycles(usize),
    Restartable,
    StartingGate(Gate),
    ActiveGate(Gate),
}

/// What a client's frontend does differently from one that answers every event at
/// once, accepts every call and sees one manager lifetime.
#[derive(Default)]
pub(crate) struct CallbackSpec {
    pub(crate) accept_probe: Option<PendingAcceptProbe>,
    pub(crate) fail_prompts: bool,
    pub(crate) lifecycle: ManagerLifecycle,
    /// These hold the frontend's answer to the call state they are named for.
    pub(crate) waiting_gate: Option<Gate>,
    pub(crate) connected_gate: Option<Gate>,
    pub(crate) call_ended_gate: Option<Gate>,
    pub(crate) call_events: EventLog<(u32, CallState)>,
    /// Takes the place of what `lifecycle` does with a manager state.
    pub(crate) manager_state: Option<Observe<ManagerState>>,
    pub(crate) message_received: Option<Observe<ReceivedChat>>,
    pub(crate) statistics: Option<Observe<Statistics>>,
}

/// Records what the core reports. An unset hook answers at once, and prompts are accepted.
#[derive(Default)]
pub(crate) struct RecordingEvents {
    pub(crate) session_status: Option<Observe<(SessionStatus, PublicKey)>>,
    pub(crate) manager_state: Option<Observe<ManagerState>>,
    pub(crate) call_state: Option<Observe<CallState>>,
    pub(crate) call_events: EventLog<(u32, CallState)>,
    pub(crate) video_lifecycle: Option<Observe<VideoLifecycleEvent>>,
    pub(crate) message_received: Option<Observe<ReceivedChat>>,
    pub(crate) prompts: PromptAnswers,
    pub(crate) fail_prompts: bool,
    pub(crate) incoming_call: Option<Observe<IncomingCall>>,
    pub(crate) incoming_call_closed: Option<Observe<u32>>,
    pub(crate) statistics: Option<Observe<Statistics>>,
    pub(crate) exact_lifecycle: Option<Arc<ExactManagerLifecycle>>,
}

impl RecordingEvents {
    pub(crate) fn handler(self) -> EventHandler {
        Arc::new(move |event| self.on_event(event))
    }

    fn on_event(&self, event: CoreEvent) -> EventAnswer {
        match event {
            CoreEvent::Manager(state) => {
                if let Some(exact) = &self.exact_lifecycle {
                    exact.observe(&state);
                }
                let observe = self.manager_state.clone();
                Box::pin(async move {
                    if let Some(observe) = &observe {
                        observe(state).await;
                    }
                    Ok(())
                })
            }
            CoreEvent::Call { call_id, state } => {
                self.call_events.record((call_id, state.clone()));
                self.observed(self.call_state.clone(), state)
            }
            CoreEvent::Session { peer_id, status } => {
                let peer = PublicKey::from_str(&peer_id).expect("the core names a peer");
                self.observed(self.session_status.clone(), (status, peer))
            }
            CoreEvent::Chat(message) => self.observed(self.message_received.clone(), message),
            CoreEvent::Video(event) => self.observed(self.video_lifecycle.clone(), event),
            CoreEvent::Statistics(stats) => self.observed(self.statistics.clone(), stats),
            CoreEvent::IncomingCallClosed { prompt_id } => {
                self.observed(self.incoming_call_closed.clone(), prompt_id)
            }
            CoreEvent::IncomingCall(call) => {
                if self.fail_prompts {
                    return Box::pin(async { Err("the accept prompt could not be shown".into()) });
                }
                if let Some(observe) = self.incoming_call.clone() {
                    // The hook's probe decides when and how the prompt is answered.
                    Box::pin(async move {
                        observe(call).await;
                        Ok(())
                    })
                } else {
                    self.prompts.answer(call.prompt_id, true);
                    Box::pin(async { Ok(()) })
                }
            }
        }
    }

    fn observed<A: Send + 'static>(&self, observe: Option<Observe<A>>, value: A) -> EventAnswer {
        Box::pin(async move {
            if let Some(observe) = observe {
                observe(value).await;
            }
            Ok(())
        })
    }
}

/// A surplus state fails inside the callback, where the core's task boundary may absorb
/// the panic. A missing `Starting` or `Stopped` fails when the test drops the harness.
/// `Active` may be missing, because a restart or shutdown can end an iteration before its
/// callback is invoked.
pub(crate) struct ExactManagerLifecycle {
    cycles: usize,
    counts: [AtomicUsize; 3],
}

impl ExactManagerLifecycle {
    fn new(cycles: usize) -> Self {
        Self {
            cycles,
            counts: [
                AtomicUsize::new(0),
                AtomicUsize::new(0),
                AtomicUsize::new(0),
            ],
        }
    }

    fn observe(&self, state: &ManagerState) {
        let (name, count) = match state {
            ManagerState::Starting => ("Starting", &self.counts[0]),
            ManagerState::Active => ("Active", &self.counts[1]),
            ManagerState::Stopped => ("Stopped", &self.counts[2]),
            ManagerState::Failed => {
                panic!("ManagerState::Failed is not part of an exact manager lifecycle")
            }
        };
        let seen = count.fetch_add(1, Relaxed) + 1;
        assert!(
            seen <= self.cycles,
            "ManagerState::{name} observed {seen} times, expected exactly {}",
            self.cycles
        );
    }

    pub(super) fn verify(&self) {
        for (name, count) in [("Starting", &self.counts[0]), ("Stopped", &self.counts[2])] {
            let seen = count.load(Relaxed);
            assert!(
                seen >= self.cycles,
                "ManagerState::{name} observed {seen} times, expected at least {}",
                self.cycles
            );
        }
    }
}

pub(crate) fn observe<A>(hook: impl Fn(A) -> Observed + Send + Sync + 'static) -> Observe<A> {
    Arc::new(hook)
}

/// A call state is added to `call_states` once the frontend has answered it.
pub(super) fn recording_callbacks(
    spec: CallbackSpec,
    is_active: Arc<AtomicBool>,
    call_states: Arc<Mutex<Vec<CallState>>>,
    session_status_probe: SessionStatusProbe,
) -> RecordingEvents {
    let CallbackSpec {
        accept_probe,
        fail_prompts,
        lifecycle,
        waiting_gate,
        connected_gate,
        call_ended_gate,
        call_events,
        manager_state,
        message_received,
        statistics,
    } = spec;
    let session_status: Observe<(SessionStatus, PublicKey)> =
        observe(move |(status, peer): (SessionStatus, PublicKey)| {
            info!("session status got called {status:?} {peer}");
            let park_connecting = session_status_probe.record(peer.as_bytes(), status.clone());
            let session_status_probe = session_status_probe.clone();
            let is_active = is_active.clone();
            Box::pin(async move {
                if park_connecting {
                    session_status_probe.wait_for_connecting_release().await;
                }
                match status {
                    SessionStatus::Connected { .. } => is_active.store(true, Relaxed),
                    SessionStatus::Inactive => is_active.store(false, Relaxed),
                    SessionStatus::Connecting | SessionStatus::Unknown => {}
                }
            })
        });

    let (exact_lifecycle, lifecycle_gate): (
        Option<Arc<ExactManagerLifecycle>>,
        Option<Observe<ManagerState>>,
    ) = match lifecycle {
        ManagerLifecycle::Single => (Some(Arc::new(ExactManagerLifecycle::new(1))), None),
        ManagerLifecycle::RevisionCycles(cycles) => {
            (Some(Arc::new(ExactManagerLifecycle::new(cycles))), None)
        }
        ManagerLifecycle::Restartable => (None, None),
        ManagerLifecycle::StartingGate(gate) => (
            None,
            Some(observe(move |state| {
                let gate = gate.clone();
                Box::pin(async move {
                    if matches!(state, ManagerState::Starting) {
                        gate.pass().await;
                    }
                })
            })),
        ),
        ManagerLifecycle::ActiveGate(gate) => (
            None,
            Some(observe(move |state| {
                let gate = gate.clone();
                Box::pin(async move {
                    if matches!(state, ManagerState::Active) {
                        gate.pass().await;
                    }
                })
            })),
        ),
    };

    let call_state: Observe<CallState> = observe(move |state| {
        info!("got call state: {state:?}");
        let call_states = call_states.clone();
        let gate = match state {
            CallState::Waiting => waiting_gate.clone(),
            CallState::Connected => connected_gate.clone(),
            CallState::CallEnded(..) => call_ended_gate.clone(),
            CallState::RoomJoin(_) | CallState::RoomLeave(_) => None,
        };
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.pass().await;
            }
            call_states.lock().unwrap().push(state);
        })
    });

    let prompts = accept_probe
        .as_ref()
        .map(|probe| probe.answers.clone())
        .unwrap_or_default();
    let incoming_call = accept_probe.as_ref().map(|probe| {
        let probe = probe.clone();
        observe(move |call: IncomingCall| {
            info!("accept prompt {} opened", call.prompt_id);
            *probe.latest_ringtone.lock().unwrap() = call.ringtone;
            probe.opened(call.prompt_id);
            Box::pin(async {})
        })
    });
    let incoming_call_closed = accept_probe.as_ref().map(|probe| {
        let probe = probe.clone();
        observe(move |prompt_id: u32| {
            info!("accept prompt {prompt_id} closed");
            probe.closed(prompt_id);
            Box::pin(async {})
        })
    });

    RecordingEvents {
        session_status: Some(session_status),
        manager_state: manager_state.or(lifecycle_gate),
        call_state: Some(call_state),
        call_events,
        video_lifecycle: None,
        message_received,
        prompts,
        fail_prompts,
        incoming_call,
        incoming_call_closed,
        statistics,
        exact_lifecycle,
    }
}
