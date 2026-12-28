//! Ordered delivery of frontend events that never makes the emitter wait, so that a
//! frontend that stops answering delays neither later events nor any teardown.
use crate::internal::SESSION_MAX_FRAME_LENGTH;
use crate::internal::call::slot::CallId;
use crate::internal::callbacks::EventHandler;
use crate::internal::runtime::spawn_task;
use crate::types::{
    CallState, ChatFile, ChatMessage, CoreEvent, IncomingCall, ManagerState, ReceivedChat,
    SessionStatus, Statistics, VideoLifecycleEvent,
};
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use iroh::PublicKey;
use std::collections::{HashMap, VecDeque};
use std::future::{Future, pending, poll_fn};
use std::pin::Pin;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::AcqRel;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use tracing::{Instrument, error};

/// Unanswered chat deliveries one call may have before the frontend counts as
/// unresponsive.
const MAX_UNANSWERED_CHAT_MESSAGES: usize = 100;
/// Unanswered chat bytes (text and attachments) one call may have outstanding:
/// four maximum-size frames.
const MAX_UNANSWERED_CHAT_BYTES: usize = 4 * SESSION_MAX_FRAME_LENGTH;

/// Prompts the frontend may have before it answers one. Each can carry a ringtone of
/// [`MAX_RINGTONE_LENGTH`](crate::internal::MAX_RINGTONE_LENGTH), and a caller can withdraw its
/// offer and call again.
const MAX_UNANSWERED_PROMPTS: usize = 3;

type Delivery = Pin<Box<dyn Future<Output = ()> + Send>>;
/// Resolves with the place it had in the [`Backlog`], if any.
type StartedDelivery = Pin<Box<dyn Future<Output = Option<Place>> + Send>>;
type Dispatcher = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// One observation for the frontend.
#[derive(Debug)]
pub(crate) enum Observation {
    Manager(ManagerState),
    Call(CallId, CallState),
    Session(SessionStatus, PublicKey),
    Chat(ReceivedChat),
    /// A video session's phase, delivered in order with the call's other events.
    Video(VideoLifecycleEvent),
    Statistics(Statistics),
    /// Shows an accept prompt the user answers through `answer_call`.
    IncomingCall(IncomingCall),
    /// The offer behind a prompt ended before the user answered it.
    IncomingCallClosed(CallId),
}

impl From<ManagerState> for Observation {
    fn from(state: ManagerState) -> Self {
        Self::Manager(state)
    }
}

impl From<VideoLifecycleEvent> for Observation {
    fn from(event: VideoLifecycleEvent) -> Self {
        Self::Video(event)
    }
}

impl From<Statistics> for Observation {
    fn from(sample: Statistics) -> Self {
        Self::Statistics(sample)
    }
}

/// What a state is about. While the frontend has not answered one state of a subject, only
/// the latest later one is kept.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Subject {
    Session(PublicKey),
    RoomConnection(CallId),
    RoomMember(CallId, String),
}

impl Subject {
    /// A room emits every other state once.
    fn of_room(call: CallId, state: &CallState) -> Option<Self> {
        match state {
            CallState::Connected => Some(Self::RoomConnection(call)),
            CallState::RoomJoin(peer) | CallState::RoomLeave(peer) => {
                Some(Self::RoomMember(call, peer.clone()))
            }
            _ => None,
        }
    }
}

/// Delivers frontend observations from one dispatcher task. Each callback is called and
/// polled once in emission order, which is when the Flutter binding posts the message to
/// Dart, where it stays until Dart runs. A callback the frontend never answers delays nothing
/// but what a peer could otherwise repeat without end:
///
/// - The next session status of a peer, and the next state of a room member, waits for the
///   answer to the one before. A newer one replaces it meanwhile. A status emitted with
///   [`Self::emit_and_wait`] never waits and holds nothing back.
/// - A prompt waits while [`MAX_UNANSWERED_PROMPTS`] are unanswered. It is dropped if its call ends.
#[derive(Clone)]
pub(crate) struct FrontendEvents {
    inner: Arc<Inner>,
}

impl FrontendEvents {
    /// The dispatcher exits once every handle is dropped and every delivery it started
    /// has been answered or abandoned.
    pub(crate) fn new(on_event: EventHandler) -> Self {
        let (sender, receiver) = unbounded_channel();
        let dispatcher: Dispatcher = Box::pin(dispatch(on_event, receiver).in_current_span());
        Self {
            inner: Arc::new(Inner {
                sender,
                unstarted: Mutex::new(Some(dispatcher)),
                waiting_video_events: Arc::default(),
            }),
        }
    }

    /// Delivers `observation` without waiting for the frontend to answer.
    pub(crate) fn emit(&self, observation: impl Into<Observation>) {
        self.send(observation.into(), None, None, None);
    }

    /// Delivers a state of the room `call` without waiting for the frontend to answer. The
    /// frontend hears no state of the room after `ended` fires.
    pub(crate) fn room_state(&self, call: CallId, state: CallState, ended: CancellationToken) {
        self.start();
        let _ = self.inner.sender.send(Dispatch::Deliver(Message {
            subject: Subject::of_room(call, &state),
            observation: Observation::Call(call, state),
            answered: None,
            failed: None,
            cancellation: Some(ended),
            charge: None,
        }));
    }

    /// Delivers a state of `call` without waiting for the frontend to answer.
    pub(crate) fn call_state(&self, call: CallId, state: CallState) {
        self.emit(Observation::Call(call, state));
    }

    /// Shows an accept prompt. The receiver resolves if the frontend failed to show it,
    /// and with an error once the frontend has handled it.
    pub(crate) fn incoming_call(&self, call: IncomingCall) -> oneshot::Receiver<()> {
        let (failed, receiver) = oneshot::channel();
        self.start();
        let _ = self.inner.sender.send(Dispatch::Deliver(Message {
            observation: Observation::IncomingCall(call),
            answered: None,
            failed: Some(failed),
            cancellation: None,
            charge: None,
            subject: None,
        }));
        receiver
    }

    /// Closes an accept prompt that the user did not answer.
    pub(crate) fn incoming_call_closed(&self, call: CallId) {
        self.emit(Observation::IncomingCallClosed(call));
    }

    /// Delivers a session status without waiting for the frontend to answer.
    pub(crate) fn session_status(&self, status: SessionStatus, peer: PublicKey) {
        self.emit(Observation::Session(status, peer));
    }

    /// Delivers a video session's phase and waits for the frontend to answer,
    /// so a stalled frontend holds one event of the session's forwarder.
    pub(crate) async fn video(&self, event: VideoLifecycleEvent) {
        let _ = self.emit_and_wait(Observation::Video(event)).await;
    }

    /// The video events of every session, old and new, that the frontend has not answered.
    pub(crate) fn waiting_video_events(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.inner.waiting_video_events)
    }

    /// Delivers a statistics sample and waits for the frontend to answer, so
    /// a stalled frontend holds one sample of the call's forwarder.
    pub(crate) async fn statistics(&self, sample: Statistics) {
        let _ = self.emit_and_wait(Observation::Statistics(sample)).await;
    }

    /// Delivers `observation` without waiting for the frontend to answer, and
    /// abandons the callback once `cancellation` fires.
    pub(crate) fn emit_until(
        &self,
        observation: impl Into<Observation>,
        cancellation: CancellationToken,
    ) {
        self.send(observation.into(), None, Some(cancellation), None);
    }

    /// Delivers `observation`; the receiver resolves once the frontend has
    /// answered. Dropping the receiver abandons the callback.
    pub(crate) fn emit_and_wait(
        &self,
        observation: impl Into<Observation>,
    ) -> oneshot::Receiver<()> {
        let (answered, receiver) = oneshot::channel();
        self.send(observation.into(), Some(answered), None, None);
        receiver
    }

    /// Delivers a chat message, which counts against its call's `backlog` until the
    /// frontend answers. The peer decides how much it sends, so a backlog past its bound
    /// ends the call through [`ChatBacklog::overflowed`] and abandons the unanswered
    /// messages. After any other end of the call they are still delivered.
    pub(crate) fn chat(
        &self,
        backlog: &ChatBacklog,
        call: CallId,
        peer: PublicKey,
        message: ChatMessage,
    ) {
        let time = message.time();
        let message = ReceivedChat {
            call_id: call.0,
            peer_id: peer.to_string(),
            text: message.text,
            time,
            attachments: message
                .attachments
                .into_iter()
                .map(|attachment| ChatFile {
                    name: attachment.name,
                    data: attachment.data,
                })
                .collect(),
        };
        let charge = backlog.charge(&message);
        let abandoned = backlog.inner.overflowed.clone();
        self.send(
            Observation::Chat(message),
            None,
            Some(abandoned),
            Some(charge),
        );
    }

    /// Resolves once every observation emitted before this call has been invoked, except for
    /// those that wait behind unanswered ones. Never waits for the frontend to answer.
    pub(crate) async fn flush_invocations(&self) {
        let (done, receiver) = oneshot::channel();
        self.start();
        if self.inner.sender.send(Dispatch::Flush(done)).is_ok() {
            let _ = receiver.await;
        }
    }

    fn send(
        &self,
        observation: Observation,
        answered: Option<oneshot::Sender<()>>,
        cancellation: Option<CancellationToken>,
        charge: Option<ChatCharge>,
    ) {
        self.start();
        // The dispatcher only stops after every handle (including this one) is
        // dropped, so the send cannot fail while `self` exists.
        let subject = match &observation {
            Observation::Session(_, peer) => Some(Subject::Session(*peer)),
            _ => None,
        };
        let _ = self.inner.sender.send(Dispatch::Deliver(Message {
            observation,
            answered,
            failed: None,
            cancellation,
            charge,
            subject,
        }));
    }

    fn start(&self) {
        let dispatcher = self
            .inner
            .unstarted
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(dispatcher) = dispatcher {
            spawn_task(dispatcher);
        }
    }
}

#[cfg(test)]
impl FrontendEvents {
    pub(crate) fn recorded() -> (Self, Heard) {
        let (sender, receiver) = unbounded_channel();
        let inner = Arc::new(Inner {
            sender,
            unstarted: Mutex::new(None),
            waiting_video_events: Arc::default(),
        });
        let heard = Heard {
            receiver,
            states: Vec::new(),
            shown: HashMap::new(),
            closed: Vec::new(),
        };
        (Self { inner }, heard)
    }
}

#[cfg(test)]
impl Default for FrontendEvents {
    /// Observations nobody hears.
    fn default() -> Self {
        Self::recorded().0
    }
}

struct Inner {
    sender: UnboundedSender<Dispatch>,
    /// The dispatcher until its first use. The Flutter constructor is synchronous and can
    /// run without an async runtime, so the first emission spawns the task.
    unstarted: Mutex<Option<Dispatcher>>,
    waiting_video_events: Arc<AtomicUsize>,
}

enum Dispatch {
    Deliver(Message),
    Flush(oneshot::Sender<()>),
}

struct Message {
    observation: Observation,
    answered: Option<oneshot::Sender<()>>,
    /// Hears of a handler that failed.
    failed: Option<oneshot::Sender<()>>,
    cancellation: Option<CancellationToken>,
    charge: Option<ChatCharge>,
    subject: Option<Subject>,
}

/// What an unanswered delivery counts against.
enum Place {
    State(Subject),
    Prompt,
}

#[derive(Default)]
struct SubjectStates {
    unanswered: usize,
    /// The latest state, which waits for the answers.
    latest: Option<Message>,
}

/// Decides when the frontend gets what a peer can repeat without end.
#[derive(Default)]
struct Backlog {
    /// What the frontend gets next.
    ready: VecDeque<Dispatch>,
    states: HashMap<Subject, SubjectStates>,
    unanswered_prompts: usize,
    waiting_prompt: Option<Message>,
}

impl Backlog {
    fn receive(&mut self, dispatch: Dispatch) {
        let Dispatch::Deliver(mut message) = dispatch else {
            return self.ready.push_back(dispatch);
        };
        if message.answered.is_some()
            && let Some(subject) = message.subject.take()
        {
            // Whoever waits for this answer repeats nothing before it comes.
            if let Some(states) = self.states.get_mut(&subject) {
                states.latest = None;
            }
        }
        if let Some(subject) = &message.subject {
            match self.states.get_mut(subject) {
                Some(states) => states.latest = Some(message),
                None => self.hand_over(message),
            }
            return;
        }
        match &message.observation {
            Observation::IncomingCall(_) if self.unanswered_prompts >= MAX_UNANSWERED_PROMPTS => {
                self.waiting_prompt = Some(message);
                return;
            }
            // The user never saw this prompt.
            Observation::IncomingCallClosed(call) if self.waits_with_prompt(*call) => {
                self.waiting_prompt = None;
                return;
            }
            Observation::IncomingCall(_)
            | Observation::IncomingCallClosed(_)
            | Observation::Call(..) => self.hand_over_session_statuses(),
            // The frontend forgets every status now.
            Observation::Manager(ManagerState::Stopped) => {
                for (subject, states) in &mut self.states {
                    if matches!(subject, Subject::Session(_)) {
                        states.latest = None;
                    }
                }
            }
            _ => {}
        }
        self.hand_over(message);
    }

    fn hand_over(&mut self, message: Message) {
        if let Some(subject) = &message.subject {
            self.states.entry(subject.clone()).or_default().unanswered += 1;
        } else if matches!(message.observation, Observation::IncomingCall(_)) {
            self.unanswered_prompts += 1;
        }
        self.ready.push_back(Dispatch::Deliver(message));
    }

    /// Keeps the order of a status towards the calls and prompts emitted after it.
    fn hand_over_session_statuses(&mut self) {
        let waiting: Vec<_> = self
            .states
            .iter_mut()
            .filter(|(subject, _)| matches!(subject, Subject::Session(_)))
            .filter_map(|(_, states)| states.latest.take())
            .collect();
        for status in waiting {
            self.hand_over(status);
        }
    }

    fn waits_with_prompt(&self, call: CallId) -> bool {
        self.waiting_prompt.as_ref().is_some_and(|message| {
            matches!(&message.observation, Observation::IncomingCall(prompt) if prompt.prompt_id == call.0)
        })
    }

    /// The frontend has answered a delivery with `place`, or it was abandoned.
    fn answered(&mut self, place: Option<Place>) {
        match place {
            Some(Place::State(subject)) => {
                let Some(states) = self.states.get_mut(&subject) else {
                    return;
                };
                states.unanswered -= 1;
                if states.unanswered > 0 {
                    return;
                }
                let latest = states.latest.take();
                self.states.remove(&subject);
                if let Some(latest) = latest {
                    self.hand_over(latest);
                }
            }
            Some(Place::Prompt) => {
                self.unanswered_prompts -= 1;
                if let Some(prompt) = self.waiting_prompt.take() {
                    self.hand_over_session_statuses();
                    self.hand_over(prompt);
                }
            }
            None => {}
        }
    }
}

/// The chat deliveries of one direct call that the frontend has not answered.
#[derive(Clone, Default)]
pub(crate) struct ChatBacklog {
    inner: Arc<BacklogState>,
}

impl ChatBacklog {
    /// Resolves once the frontend has fallen too far behind on this call's chat.
    pub(crate) async fn overflowed(&self) {
        self.inner.overflowed.cancelled().await;
    }

    fn charge(&self, message: &ReceivedChat) -> ChatCharge {
        let bytes = message.text.len()
            + message
                .attachments
                .iter()
                .map(|attachment| attachment.name.len() + attachment.data.len())
                .sum::<usize>();
        let state = &self.inner;
        let messages = state.messages.fetch_add(1, AcqRel) + 1;
        let total_bytes = state.bytes.fetch_add(bytes, AcqRel) + bytes;
        if (messages > MAX_UNANSWERED_CHAT_MESSAGES || total_bytes > MAX_UNANSWERED_CHAT_BYTES)
            && !state.overflowed.is_cancelled()
        {
            error!(
                event = "frontend_chat_backlog_overflow",
                unanswered_messages = messages,
                unanswered_bytes = total_bytes,
                "the frontend stopped answering chat deliveries; ending the call"
            );
            state.overflowed.cancel();
        }
        ChatCharge {
            backlog: Arc::clone(&self.inner),
            bytes,
        }
    }
}

#[derive(Default)]
struct BacklogState {
    messages: AtomicUsize,
    bytes: AtomicUsize,
    overflowed: CancellationToken,
}

/// One unanswered chat delivery. Dropping it, when the frontend answers or the
/// delivery is abandoned, returns its share of the backlog.
struct ChatCharge {
    backlog: Arc<BacklogState>,
    bytes: usize,
}

impl Drop for ChatCharge {
    fn drop(&mut self) {
        self.backlog.messages.fetch_sub(1, AcqRel);
        self.backlog.bytes.fetch_sub(self.bytes, AcqRel);
    }
}

/// Everything the frontend would hear, in order, for tests that need no dispatcher.
#[cfg(test)]
pub(crate) struct Heard {
    receiver: UnboundedReceiver<Dispatch>,
    states: Vec<CallState>,
    shown: HashMap<CallId, Option<oneshot::Sender<()>>>,
    closed: Vec<CallId>,
}

#[cfg(test)]
impl Heard {
    fn collect(&mut self) {
        while let Ok(dispatch) = self.receiver.try_recv() {
            let Dispatch::Deliver(Message {
                observation,
                failed,
                ..
            }) = dispatch
            else {
                continue;
            };
            match observation {
                Observation::Call(_, state) => self.states.push(state),
                Observation::IncomingCall(call) => {
                    self.shown.insert(CallId(call.prompt_id), failed);
                }
                Observation::IncomingCallClosed(call) => self.closed.push(call),
                _ => {}
            }
        }
    }

    /// The call states emitted since the last look.
    pub(crate) fn call_states(&mut self) -> Vec<CallState> {
        self.collect();
        std::mem::take(&mut self.states)
    }

    /// How many prompts the frontend was asked to show.
    pub(crate) fn prompts_shown(&mut self) -> usize {
        self.collect();
        self.shown.len()
    }

    /// Whether the frontend was told to close the prompt of `call`.
    pub(crate) fn is_closed(&mut self, call: CallId) -> bool {
        self.collect();
        self.closed.contains(&call)
    }

    /// The frontend fails to show the prompt of `call`.
    pub(crate) fn fail_prompt(&mut self, call: CallId) {
        self.collect();
        let failed = self.shown.get_mut(&call).and_then(Option::take);
        let _ = failed.expect("the prompt is shown").send(());
    }
}

/// Hands `event` to the frontend and logs a handler that failed, which costs
/// that event alone. `failed` hears of that too.
fn invoke(
    on_event: &EventHandler,
    observation: Observation,
    failed: Option<oneshot::Sender<()>>,
) -> Delivery {
    let event = match observation {
        Observation::Manager(state) => CoreEvent::Manager(state),
        Observation::Call(call, state) => CoreEvent::Call {
            call_id: call.0,
            state,
        },
        Observation::Session(status, peer) => CoreEvent::Session {
            peer_id: peer.to_string(),
            status,
        },
        Observation::Chat(message) => CoreEvent::Chat(message),
        Observation::Video(event) => CoreEvent::Video(event),
        Observation::Statistics(sample) => CoreEvent::Statistics(sample),
        Observation::IncomingCallClosed(call) => {
            CoreEvent::IncomingCallClosed { prompt_id: call.0 }
        }
        Observation::IncomingCall(call) => CoreEvent::IncomingCall(call),
    };
    let on_event = Arc::clone(on_event);
    Box::pin(async move {
        if let Err(error) = on_event(event).await {
            error!(event = "frontend_callback_failed", %error);
            if let Some(failed) = failed {
                let _ = failed.send(());
            }
        }
    })
}

async fn dispatch(on_event: EventHandler, mut receiver: UnboundedReceiver<Dispatch>) {
    let mut in_flight: FuturesUnordered<StartedDelivery> = FuturesUnordered::new();
    let mut backlog = Backlog::default();
    loop {
        let Some(next) = backlog.ready.pop_front() else {
            select! {
                biased;
                received = receiver.recv() => match received {
                    Some(dispatch) => backlog.receive(dispatch),
                    None => break,
                },
                Some(place) = in_flight.next(), if !in_flight.is_empty() => {
                    backlog.answered(place);
                }
            }
            continue;
        };
        let Message {
            observation,
            answered,
            failed,
            cancellation,
            charge,
            subject,
        } = match next {
            Dispatch::Deliver(message) => message,
            Dispatch::Flush(done) => {
                let _ = done.send(());
                continue;
            }
        };
        let place = match observation {
            Observation::IncomingCall(_) => Some(Place::Prompt),
            _ => subject.map(Place::State),
        };
        let delivery = deliver(
            invoke(&on_event, observation, failed),
            answered,
            cancellation,
            charge,
        );
        // Exempt from the task's cooperative budget. An exhausted budget would make the first
        // poll below return before it invokes the callback, which then runs out of order or
        // never.
        let mut delivery: StartedDelivery = Box::pin(tokio::task::unconstrained(async move {
            delivery.await;
            place
        }));
        // Poll once before taking the next observation, so that callbacks are invoked in
        // emission order.
        match poll_fn(|cx| Poll::Ready(delivery.as_mut().poll(cx))).await {
            Poll::Pending => in_flight.push(delivery),
            Poll::Ready(place) => backlog.answered(place),
        }
    }
    // Deliveries already invoked, such as the final `Stopped` or `CallEnded`, run until
    // the frontend answers.
    while in_flight.next().await.is_some() {}
}

async fn deliver(
    callback: impl Future<Output = ()>,
    mut answered: Option<oneshot::Sender<()>>,
    cancellation: Option<CancellationToken>,
    charge: Option<ChatCharge>,
) {
    let completed = {
        let cancelled = async {
            match &cancellation {
                Some(cancellation) => cancellation.cancelled().await,
                None => pending().await,
            }
        };
        let abandoned = async {
            match answered.as_mut() {
                Some(answered) => answered.closed().await,
                None => pending().await,
            }
        };
        select! {
            biased;
            _ = cancelled => false,
            _ = abandoned => false,
            _ = callback => true,
        }
    };
    drop(charge);
    if completed && let Some(answered) = answered {
        let _ = answered.send(());
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    #[cfg(feature = "flutter")]
    use crate::flutter::frontend_handler;
    use crate::types::{
        VideoLifecycleEvent, VideoPhase, VideoRole, VideoSessionId, VideoSessionIdentity,
        VideoSource,
    };
    #[cfg(feature = "flutter")]
    use chrono::Local;
    use futures_util::FutureExt;
    use iroh::SecretKey;
    use std::pin::pin;
    #[cfg(feature = "flutter")]
    use std::sync::Mutex as StdMutex;
    use std::sync::atomic::Ordering::SeqCst;
    use std::time::Duration;
    use tokio::sync::Semaphore;
    use tokio::time::{sleep, timeout};

    /// An event the frontend has not answered, counted while the dispatcher retains it.
    struct Unanswered(Arc<AtomicUsize>);

    impl Drop for Unanswered {
        fn drop(&mut self) {
            self.0.fetch_sub(1, SeqCst);
        }
    }

    /// A frontend that answers nothing until it wakes up, and what it was told.
    struct SleepingFrontend {
        events: FrontendEvents,
        told: Arc<Mutex<Vec<String>>>,
        unanswered: Arc<AtomicUsize>,
        awake: Arc<Semaphore>,
    }

    impl SleepingFrontend {
        fn new() -> Self {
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

        async fn wake_up(&self) {
            self.answer(Semaphore::MAX_PERMITS / 2, 0).await;
        }

        /// Answers up to `events`, oldest first, until `left` are unanswered.
        async fn answer(&self, events: usize, left: usize) {
            self.awake.add_permits(events);
            let answered = async {
                while self.unanswered.load(SeqCst) > left {
                    sleep(Duration::from_millis(1)).await;
                }
            };
            timeout(Duration::from_secs(5), answered).await.unwrap();
            self.events.flush_invocations().await;
        }

        fn told(&self) -> Vec<String> {
            std::mem::take(&mut *self.told.lock().unwrap())
        }
    }

    /// One contact can end dozens of sessions a second.
    #[tokio::test]
    async fn a_sleeping_frontend_holds_two_statuses_per_peer_and_wakes_up_to_the_last() {
        let frontend = SleepingFrontend::new();
        let events = &frontend.events;
        let [amara, bjorn] = [(); 2].map(|()| SecretKey::generate().public());
        for _ in 0..10_000 {
            events.session_status(SessionStatus::Inactive, amara);
            events.session_status(SessionStatus::Unknown, amara);
        }
        events.session_status(SessionStatus::Connecting, amara);
        events.session_status(SessionStatus::Inactive, bjorn);
        events.flush_invocations().await;

        assert_eq!(
            frontend.told(),
            [format!("{amara} Inactive"), format!("{bjorn} Inactive")]
        );
        assert_eq!(frontend.unanswered.load(SeqCst), 2);

        frontend.wake_up().await;

        assert_eq!(frontend.told(), [format!("{amara} Connecting")]);
    }

    /// The frontend must hear Connecting before a dial goes on, and can hear of a session
    /// of the peer's own meanwhile.
    #[tokio::test]
    async fn a_status_that_a_dial_waits_for_neither_waits_nor_holds_back_later_ones() {
        let frontend = SleepingFrontend::new();
        let events = &frontend.events;
        let peer = SecretKey::generate().public();
        let connecting =
            || events.emit_and_wait(Observation::Session(SessionStatus::Connecting, peer));
        let first = connecting();
        events.session_status(SessionStatus::Inactive, peer);
        events.session_status(SessionStatus::Unknown, peer);
        let mut second = pin!(connecting());
        events.flush_invocations().await;

        assert_eq!(
            frontend.told(),
            [
                format!("{peer} Connecting"),
                format!("{peer} Inactive"),
                format!("{peer} Connecting")
            ],
            "the dial's status is newer than the one that waited"
        );
        assert!(second.as_mut().now_or_never().is_none());

        frontend.wake_up().await;

        assert!(frontend.told().is_empty());
        assert_eq!((first.await, second.await), (Ok(()), Ok(())));
    }

    #[tokio::test]
    async fn a_status_stays_ahead_of_the_calls_and_prompts_after_it() {
        let frontend = SleepingFrontend::new();
        let events = &frontend.events;
        let peer = SecretKey::generate().public();
        let inactive = || events.session_status(SessionStatus::Inactive, peer);
        let connecting = || events.session_status(SessionStatus::Connecting, peer);
        let room = |state| events.room_state(CallId(2), state, CancellationToken::new());

        inactive();
        connecting();
        room(CallState::RoomJoin("amara".into()));
        room(CallState::RoomLeave("amara".into()));
        let _shown = events.incoming_call(prompt(3, peer));
        inactive();
        events.incoming_call_closed(CallId(3));
        connecting();
        events.call_state(CallId(4), CallState::Connected);
        inactive();
        events.flush_invocations().await;

        assert_eq!(
            frontend.told(),
            [
                format!("{peer} Inactive"),
                "2 RoomJoin(\"amara\")".to_string(),
                format!("{peer} Connecting"),
                "prompt 3".to_string(),
                format!("{peer} Inactive"),
                "closed 3".to_string(),
                format!("{peer} Connecting"),
                "4 Connected".to_string(),
            ]
        );
        // Four statuses are with the frontend. The last one waits for all of their answers.
        frontend.answer(1, 7).await;
        assert!(frontend.told().is_empty());
        frontend.wake_up().await;
        let mut later = frontend.told();
        later.sort();
        let mut expected = [
            format!("{peer} Inactive"),
            "2 RoomLeave(\"amara\")".to_string(),
        ];
        expected.sort();
        assert_eq!(later, expected);
    }

    /// The frontend forgets every status with the manager's Stopped.
    #[tokio::test]
    async fn no_status_of_a_manager_lifetime_follows_its_end() {
        let frontend = SleepingFrontend::new();
        let events = &frontend.events;
        let peer = SecretKey::generate().public();
        let gone = SecretKey::generate().public();
        for peer in [peer, gone] {
            events.session_status(SessionStatus::Inactive, peer);
            events.session_status(SessionStatus::Connecting, peer);
        }
        events.room_state(
            CallId(7),
            CallState::RoomJoin("amara".into()),
            CancellationToken::new(),
        );
        events.room_state(
            CallId(7),
            CallState::RoomLeave("amara".into()),
            CancellationToken::new(),
        );
        events.emit(ManagerState::Stopped);
        events.flush_invocations().await;
        assert_eq!(
            frontend.told(),
            [
                format!("{peer} Inactive"),
                format!("{gone} Inactive"),
                "7 RoomJoin(\"amara\")".to_string(),
                "Stopped".to_string()
            ]
        );
        // The next lifetime.
        events.session_status(SessionStatus::Unknown, peer);
        frontend.wake_up().await;

        let mut later = frontend.told();
        later.sort();
        let mut expected = [
            format!("{peer} Unknown"),
            "7 RoomLeave(\"amara\")".to_string(),
        ];
        expected.sort();
        assert_eq!(later, expected);
    }

    /// A caller can withdraw its offer and call again, each time with a large ringtone.
    #[tokio::test]
    async fn a_sleeping_frontend_gets_three_prompts_and_then_the_one_that_still_rings() {
        let frontend = SleepingFrontend::new();
        let events = &frontend.events;
        let peer = SecretKey::generate().public();
        for call in 1..=10 {
            let _shown = events.incoming_call(prompt(call, peer));
            events.incoming_call_closed(CallId(call));
        }
        events.flush_invocations().await;
        assert_eq!(
            frontend.told(),
            [
                "prompt 1", "closed 1", "prompt 2", "closed 2", "prompt 3", "closed 3"
            ]
        );

        events.session_status(SessionStatus::Inactive, peer);
        events.session_status(SessionStatus::Connecting, peer);
        let mut failed = events.incoming_call(prompt(11, peer));
        events.flush_invocations().await;
        assert_eq!(frontend.told(), [format!("{peer} Inactive")]);
        events.incoming_call_closed(CallId(3));
        events.flush_invocations().await;
        assert_eq!(
            frontend.told(),
            [format!("{peer} Connecting"), "closed 3".to_string()],
            "the end of another call leaves the prompt waiting"
        );
        events.session_status(SessionStatus::Inactive, peer);
        assert!(matches!(
            failed.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));

        frontend.wake_up().await;

        assert_eq!(
            frontend.told(),
            [format!("{peer} Inactive"), "prompt 11".to_string()]
        );
        // Awake, it gets each prompt at once.
        for call in 12..=20 {
            let _shown = events.incoming_call(prompt(call, peer));
            events.flush_invocations().await;
            assert_eq!(frontend.told(), [format!("prompt {call}")]);
        }
    }

    /// One member can join and leave hundreds of times a second.
    #[tokio::test]
    async fn a_sleeping_frontend_holds_two_states_per_room_member_and_wakes_up_to_the_last() {
        let frontend = SleepingFrontend::new();
        let room = |state| {
            let events = &frontend.events;
            events.room_state(CallId(7), state, CancellationToken::new());
        };
        let join = |member: &str| room(CallState::RoomJoin(member.into()));
        let leave = |member: &str| room(CallState::RoomLeave(member.into()));

        room(CallState::Waiting);
        for _ in 0..10_000 {
            room(CallState::Connected);
            join("amara");
            leave("amara");
            join("björn");
            leave("björn");
        }
        join("björn");
        frontend.events.flush_invocations().await;

        assert_eq!(
            frontend.told(),
            [
                "7 Waiting",
                "7 Connected",
                "7 RoomJoin(\"amara\")",
                "7 RoomJoin(\"björn\")"
            ]
        );
        assert_eq!(frontend.unanswered.load(SeqCst), 4);

        frontend.wake_up().await;

        let mut later = frontend.told();
        later.sort();
        assert_eq!(
            later,
            [
                "7 Connected",
                "7 RoomJoin(\"björn\")",
                "7 RoomLeave(\"amara\")"
            ]
        );
        // Awake, it hears every state again.
        join("amara");
        frontend.events.flush_invocations().await;
        frontend.wake_up().await;
        leave("amara");
        frontend.events.flush_invocations().await;
        assert_eq!(
            frontend.told(),
            ["7 RoomJoin(\"amara\")", "7 RoomLeave(\"amara\")"]
        );
    }

    #[tokio::test]
    async fn no_state_of_a_room_follows_its_end_and_the_next_room_starts_afresh() {
        let frontend = SleepingFrontend::new();
        let events = &frontend.events;
        let ended = CancellationToken::new();
        let member = || "amara".to_string();
        events.room_state(CallId(7), CallState::RoomJoin(member()), ended.clone());
        events.room_state(CallId(7), CallState::RoomLeave(member()), ended.clone());
        events.flush_invocations().await;
        assert_eq!(frontend.told(), ["7 RoomJoin(\"amara\")"]);

        ended.cancel();
        events.call_state(CallId(7), CallState::CallEnded(String::new(), false));
        let next = CancellationToken::new();
        events.room_state(CallId(8), CallState::RoomJoin(member()), next.clone());
        events.room_state(CallId(8), CallState::RoomLeave(member()), next);
        events.flush_invocations().await;

        assert_eq!(
            frontend.told(),
            ["7 CallEnded(\"\", false)", "8 RoomJoin(\"amara\")"]
        );
        frontend.wake_up().await;

        assert_eq!(frontend.told(), ["8 RoomLeave(\"amara\")"]);
    }

    fn prompt(call: u32, peer: PublicKey) -> IncomingCall {
        IncomingCall {
            prompt_id: call,
            peer_id: peer.to_string(),
            ringtone: None,
        }
    }

    fn chat_of(text: usize, file_name: usize, file: usize) -> ReceivedChat {
        ReceivedChat {
            call_id: 7,
            peer_id: String::new(),
            text: "a".repeat(text),
            time: String::new(),
            attachments: vec![ChatFile {
                name: "b".repeat(file_name),
                data: vec![0; file],
            }],
        }
    }

    #[test]
    fn an_unanswered_chat_may_reach_its_limits_and_overflows_past_them() {
        let overflowed = |backlog: &ChatBacklog| backlog.inner.overflowed.is_cancelled();

        let backlog = ChatBacklog::default();
        let mut held: Vec<_> = (0..MAX_UNANSWERED_CHAT_MESSAGES)
            .map(|_| backlog.charge(&chat_of(1, 1, 1)))
            .collect();
        assert!(!overflowed(&backlog));
        // An answer gives its place back.
        held.pop();
        held.push(backlog.charge(&chat_of(0, 0, 0)));
        assert!(!overflowed(&backlog));
        held.push(backlog.charge(&chat_of(0, 0, 0)));
        assert!(overflowed(&backlog));

        let backlog = ChatBacklog::default();
        let largest = chat_of(0, 0, SESSION_MAX_FRAME_LENGTH);
        let _files: Vec<_> = (0..4).map(|_| backlog.charge(&largest)).collect();
        assert!(!overflowed(&backlog), "four of the largest messages fit");

        let backlog = ChatBacklog::default();
        let all_but_five = chat_of(0, 0, MAX_UNANSWERED_CHAT_BYTES - 5);
        drop(backlog.charge(&all_but_five));
        let _file = backlog.charge(&all_but_five);
        let _text_and_name = backlog.charge(&chat_of(2, 3, 0));
        assert!(!overflowed(&backlog), "the limit itself is allowed");
        let _one_more = backlog.charge(&chat_of(1, 0, 0));
        assert!(overflowed(&backlog));
    }

    /// The forwarder of a video session or of a call's statistics holds one event at a time,
    /// however long the frontend takes. The events keep their order with the call states.
    #[tokio::test]
    async fn a_forwarded_event_waits_for_the_frontend_to_answer_the_one_before() {
        let (told, mut heard) = unbounded_channel();
        let answers = Arc::new(Semaphore::new(0));
        let events = {
            let answers = Arc::clone(&answers);
            FrontendEvents::new(Arc::new(move |event| {
                let (name, waits) = match event {
                    CoreEvent::Call { state, .. } => (format!("{state:?}"), false),
                    CoreEvent::Video(event) => (format!("{:?}", event.phase), true),
                    CoreEvent::Statistics(sample) => (format!("{} ms", sample.latency), true),
                    _ => return Box::pin(async { Ok(()) }),
                };
                told.send(name).unwrap();
                let answers = Arc::clone(&answers);
                Box::pin(async move {
                    if waits {
                        answers.acquire().await?.forget();
                    }
                    Ok(())
                })
            }))
        };
        events.call_state(CallId(7), CallState::Connected);
        let forwarder = tokio::spawn({
            let events = events.clone();
            async move {
                for phase in [VideoPhase::Active, VideoPhase::Terminal] {
                    let event = VideoLifecycleEvent {
                        identity: VideoSessionIdentity {
                            peer_id: String::new(),
                            session_id: VideoSessionId([0; 16]),
                        },
                        role: VideoRole::Sender,
                        source: VideoSource::Display,
                        phase,
                        terminal_reason: None,
                    };
                    events.video(event).await;
                }
                for latency in [20, 30] {
                    let sample = Statistics {
                        latency,
                        ..Statistics::default()
                    };
                    events.statistics(sample).await;
                }
            }
        });

        assert_eq!(heard.recv().await.unwrap(), "Connected");
        for expected in ["Active", "Terminal", "20 ms", "30 ms"] {
            assert_eq!(heard.recv().await.unwrap(), expected);
            for _ in 0..20 {
                tokio::task::yield_now().await;
            }
            events.flush_invocations().await;
            assert!(heard.try_recv().is_err(), "{expected} is not answered yet");
            answers.add_permits(1);
        }
        forwarder.await.unwrap();
    }

    /// A contact sends a file and a message, then hangs up. Dart is still saving the
    /// file when the message and the end of the call arrive.
    #[cfg(feature = "flutter")]
    #[tokio::test]
    async fn a_message_reaches_dart_before_the_end_of_its_call() {
        let heard = Arc::new(StdMutex::new(Vec::new()));
        let disk = Arc::new(Semaphore::new(0));
        let (chats, states, saving) = (heard.clone(), heard.clone(), disk.clone());
        // One Dart function, as the binding passes to the core. The dispatcher
        // invokes it for each event in turn without waiting for the answer.
        let events = FrontendEvents::new(frontend_handler(Arc::new(move |event: CoreEvent| {
            match &event {
                CoreEvent::Chat(message) => {
                    chats.lock().unwrap().push(message.text.clone());
                    let saving = saving.clone();
                    return Box::pin(async move {
                        let _saved = saving.acquire().await?;
                        Ok(())
                    });
                }
                CoreEvent::Call { state, .. } => {
                    states.lock().unwrap().push(format!("{state:?}"));
                }
                _ => {}
            }
            Box::pin(async { Ok(()) }) as _
        })));
        let backlog = ChatBacklog::default();
        let receiver = SecretKey::generate().public();
        for text in ["here are the scans", "the diagnosis is on page two"] {
            events.chat(
                &backlog,
                CallId(7),
                receiver,
                ChatMessage {
                    text: text.to_string(),
                    receiver,
                    timestamp: Local::now(),
                    attachments: Vec::new(),
                },
            );
        }
        events.call_state(CallId(7), CallState::CallEnded(String::new(), true));
        events.flush_invocations().await;
        disk.add_permits(2);
        while heard.lock().unwrap().len() < 3 {
            tokio::task::yield_now().await;
        }

        assert_eq!(
            *heard.lock().unwrap(),
            [
                "here are the scans",
                "the diagnosis is on page two",
                "CallEnded(\"\", true)"
            ]
        );
    }
}
