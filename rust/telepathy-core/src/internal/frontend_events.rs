//! Ordered delivery of frontend observations that never makes the emitter wait.
//!
//! Resource owners (session workers, call and room controllers, the manager)
//! hand every observation for the frontend to one dispatcher task instead of
//! awaiting the callback themselves, so a frontend that stops answering delays
//! neither later observations nor any teardown that joins those owners.
use crate::internal::SESSION_MAX_FRAME_LENGTH;
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::runtime::spawn_task;
use crate::types::{CallState, ChatMessage, ManagerState, SessionStatus};
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use iroh::PublicKey;
use std::collections::HashMap;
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

/// Unanswered chat deliveries one call may have outstanding before the
/// frontend counts as unresponsive. A frontend that answers each delivery as it
/// arrives never has more than a handful outstanding.
const MAX_UNANSWERED_CHAT_MESSAGES: usize = 100;
/// Unanswered chat bytes (text and attachments) one call may have outstanding:
/// four maximum-size frames.
const MAX_UNANSWERED_CHAT_BYTES: usize = 4 * SESSION_MAX_FRAME_LENGTH;

type Delivery<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
type Dispatcher = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// One observation for the frontend.
#[derive(Debug)]
pub(crate) enum Observation {
    Manager(ManagerState),
    Call(CallState),
    Session(SessionStatus, PublicKey),
    Chat(ChatMessage),
}

impl From<ManagerState> for Observation {
    fn from(state: ManagerState) -> Self {
        Self::Manager(state)
    }
}

impl From<CallState> for Observation {
    fn from(state: CallState) -> Self {
        Self::Call(state)
    }
}

/// Delivers frontend observations from one dispatcher task, owned by the handle.
///
/// The frontend treats call, session and manager states as levels, so they must
/// reach it in emission order. Each observation is *invoked* in that order: the
/// callback is called and its future polled once, which is when the Flutter
/// binding posts the message to Dart. Completion is tracked separately, so a
/// callback the frontend never answers delays neither later observations nor
/// the task that emitted it. A peer's newer session status abandons its older
/// unanswered one that nobody waits for, so a stalled frontend retains one such
/// status per peer however often the connection monitor reports it. A status
/// emitted with [`Self::emit_and_wait`] (a dial waiting for its `Connecting`
/// to be answered) is bounded by its waiter and is never abandoned this way.
#[derive(Clone)]
pub(crate) struct FrontendEvents {
    inner: Arc<Inner>,
}

struct Inner {
    sender: UnboundedSender<Dispatch>,
    /// The dispatcher until its first use. The handle can be built on a thread
    /// without an async runtime (the Flutter constructor is synchronous), so the
    /// task is spawned by the first emission, which always runs on the runtime.
    unstarted: Mutex<Option<Dispatcher>>,
}

enum Dispatch {
    Deliver {
        observation: Observation,
        answered: Option<oneshot::Sender<()>>,
        cancellation: Option<CancellationToken>,
        charge: Option<ChatCharge>,
    },
    Flush(oneshot::Sender<()>),
}

impl FrontendEvents {
    /// Creates the dispatcher for `callbacks`. It exits once every
    /// `FrontendEvents` handle is dropped and every delivery it started has
    /// been answered or abandoned.
    pub(crate) fn new<C>(callbacks: Arc<C>) -> Self
    where
        C: CoreCallbacks + Send + Sync + 'static,
    {
        let (sender, receiver) = unbounded_channel();
        let dispatcher: Dispatcher = Box::pin(dispatch(callbacks, receiver).in_current_span());
        Self {
            inner: Arc::new(Inner {
                sender,
                unstarted: Mutex::new(Some(dispatcher)),
            }),
        }
    }

    /// Delivers `observation` without waiting for the frontend to answer.
    pub(crate) fn emit(&self, observation: impl Into<Observation>) {
        self.send(observation.into(), None, None, None);
    }

    /// Delivers a call state without waiting for the frontend to answer.
    pub(crate) fn call_state(&self, state: CallState) {
        self.emit(state);
    }

    /// Delivers a session status without waiting for the frontend to answer.
    pub(crate) fn session_status(&self, status: SessionStatus, peer: PublicKey) {
        self.emit(Observation::Session(status, peer));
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

    /// Delivers a chat message received on the call that owns `backlog`. The
    /// message counts against that call's backlog until the frontend answers;
    /// a backlog past its bound reports the frontend unresponsive through
    /// [`ChatBacklog::overflowed`], so the call ends instead of buffering
    /// without limit what a remote peer sends. That also abandons the call's
    /// unanswered messages. Any other end of the call leaves them to be
    /// delivered, because a peer can hang up right after its last message.
    pub(crate) fn chat(&self, backlog: &ChatBacklog, message: ChatMessage) {
        let charge = backlog.charge(&message);
        let abandoned = backlog.inner.overflowed.clone();
        self.send(
            Observation::Chat(message),
            None,
            Some(abandoned),
            Some(charge),
        );
    }

    /// Resolves once every observation emitted before this call has been
    /// invoked. Never waits for the frontend to answer.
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
        let _ = self.inner.sender.send(Dispatch::Deliver {
            observation,
            answered,
            cancellation,
            charge,
        });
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

/// The chat deliveries of one direct call that the frontend has not answered.
#[derive(Clone, Default)]
pub(crate) struct ChatBacklog {
    inner: Arc<BacklogState>,
}

#[derive(Default)]
struct BacklogState {
    messages: AtomicUsize,
    bytes: AtomicUsize,
    overflowed: CancellationToken,
}

impl ChatBacklog {
    /// Resolves once the frontend has fallen too far behind on this call's chat.
    pub(crate) async fn overflowed(&self) {
        self.inner.overflowed.cancelled().await;
    }

    fn charge(&self, message: &ChatMessage) -> ChatCharge {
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

fn invoke<C>(callbacks: &C, observation: Observation) -> Delivery<'_>
where
    C: CoreCallbacks + Send + Sync + 'static,
{
    match observation {
        Observation::Manager(state) => Box::pin(callbacks.manager_state(state)),
        Observation::Call(state) => Box::pin(callbacks.call_state(state)),
        Observation::Session(status, peer) => Box::pin(callbacks.session_status(status, peer)),
        Observation::Chat(message) => Box::pin(callbacks.message_received(message)),
    }
}

async fn dispatch<C>(callbacks: Arc<C>, mut receiver: UnboundedReceiver<Dispatch>)
where
    C: CoreCallbacks + Send + Sync + 'static,
{
    let mut in_flight = FuturesUnordered::new();
    // The cancellation of each peer's latest unanswered session status.
    let mut session_statuses: HashMap<PublicKey, CancellationToken> = HashMap::new();
    loop {
        select! {
            biased;
            next = receiver.recv() => match next {
                Some(Dispatch::Deliver { observation, answered, mut cancellation, charge }) => {
                    // A session status's own token: a newer status for the peer
                    // cancels it, and so does its end, so the entry can be forgotten.
                    // A status someone waits for keeps its delivery.
                    let mut session_token = None;
                    if let Observation::Session(_, peer) = &observation
                        && answered.is_none()
                    {
                        let superseded = cancellation
                            .as_ref()
                            .map_or_else(CancellationToken::new, CancellationToken::child_token);
                        session_statuses.retain(|_, delivery| !delivery.is_cancelled());
                        if let Some(older) = session_statuses.insert(*peer, superseded.clone()) {
                            older.cancel();
                        }
                        cancellation = Some(superseded.clone());
                        session_token = Some(superseded);
                    }
                    let delivery = deliver(
                        invoke(&*callbacks, observation),
                        answered,
                        cancellation,
                        charge,
                    );
                    // Exempt from the task's cooperative budget: an exhausted budget
                    // would make the first poll below return before invoking the
                    // callback, invoking it out of order later, or never once a newer
                    // session status supersedes it.
                    let mut delivery: Delivery<'_> = Box::pin(tokio::task::unconstrained(async move {
                        delivery.await;
                        if let Some(session_token) = session_token {
                            session_token.cancel();
                        }
                    }));
                    // Poll once before taking the next observation, so invocations
                    // happen in emission order even when an earlier callback is
                    // still waiting for the frontend.
                    if poll_fn(|cx| Poll::Ready(delivery.as_mut().poll(cx)))
                        .await
                        .is_pending()
                    {
                        in_flight.push(delivery);
                    }
                }
                Some(Dispatch::Flush(done)) => {
                    let _ = done.send(());
                }
                None => break,
            },
            Some(()) = in_flight.next(), if !in_flight.is_empty() => {}
        }
    }
    // Let deliveries that are already invoked (such as the final `Stopped` or a
    // terminal `CallEnded`) run until the frontend answers; abandonable ones end
    // with their cancellation.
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

/// Everything the frontend would hear, in order, for tests that need no dispatcher.
#[cfg(test)]
pub(crate) struct Heard(UnboundedReceiver<Dispatch>);

#[cfg(test)]
impl Heard {
    /// The call states emitted since the last look.
    pub(crate) fn call_states(&mut self) -> Vec<CallState> {
        std::iter::from_fn(|| self.0.try_recv().ok())
            .filter_map(|dispatch| match dispatch {
                Dispatch::Deliver {
                    observation: Observation::Call(state),
                    ..
                } => Some(state),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
impl FrontendEvents {
    pub(crate) fn recorded() -> (Self, Heard) {
        let (sender, receiver) = unbounded_channel();
        let inner = Arc::new(Inner {
            sender,
            unstarted: Mutex::new(None),
        });
        (Self { inner }, Heard(receiver))
    }
}

#[cfg(test)]
impl Default for FrontendEvents {
    /// Observations nobody hears.
    fn default() -> Self {
        Self::recorded().0
    }
}

#[cfg(all(test, feature = "native"))]
pub(crate) mod tests {
    use super::*;
    use crate::native::NativeCallbacks;
    use iroh::SecretKey;
    use std::sync::atomic::Ordering::SeqCst;
    use std::time::Duration;
    use tokio::time::{sleep, timeout};

    /// A status callback the frontend has not answered, counted while the
    /// dispatcher retains it.
    struct Unanswered(Arc<AtomicUsize>);

    impl Drop for Unanswered {
        fn drop(&mut self) {
            self.0.fetch_sub(1, SeqCst);
        }
    }

    #[tokio::test]
    async fn a_stalled_frontend_retains_one_session_status_per_peer() {
        let invoked = Arc::new(Mutex::new(Vec::new()));
        let retained = Arc::new(AtomicUsize::new(0));
        let session_status = {
            let (invoked, retained) = (Arc::clone(&invoked), Arc::clone(&retained));
            move |(peer, status): (String, SessionStatus)| -> Delivery<'static> {
                invoked.lock().unwrap().push((peer, status));
                retained.fetch_add(1, SeqCst);
                let unanswered = Unanswered(Arc::clone(&retained));
                Box::pin(async move {
                    let _unanswered = unanswered;
                    pending::<()>().await
                })
            }
        };
        let callbacks = NativeCallbacks::new(
            |_, _, _, _| {},
            |_| Box::pin(async {}),
            session_status,
            |_| Box::pin(async {}),
            |_| Box::pin(async {}),
            |_| Box::pin(async {}),
            |_| Box::pin(async {}),
        );
        let events = FrontendEvents::new(Arc::new(callbacks));
        let amara = SecretKey::generate().public();
        let bjorn = SecretKey::generate().public();

        // A dial waits for its Connecting to be answered; later statuses must
        // not abandon that wait.
        let mut dial_answered =
            events.emit_and_wait(Observation::Session(SessionStatus::Connecting, amara));

        // The connection monitor reports one peer every second while the
        // frontend is stalled; the other peer reported once.
        for _ in 0..300 {
            let status = SessionStatus::Connected {
                relayed: false,
                remote_address: "203.0.113.7:4433".into(),
            };
            events.session_status(status, amara);
        }
        events.session_status(SessionStatus::Inactive, bjorn);
        events.flush_invocations().await;

        assert_eq!(
            invoked.lock().unwrap().len(),
            302,
            "every status still reaches the frontend in order"
        );
        let settled = async {
            while retained.load(SeqCst) > 3 {
                sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(Duration::from_secs(5), settled)
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "{} unanswered statuses retained; expected the dial's and one per peer",
                    retained.load(SeqCst)
                )
            });
        assert_eq!(retained.load(SeqCst), 3);
        assert!(
            matches!(
                dial_answered.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ),
            "the dial's wait for its Connecting answer must stay open"
        );
    }
}

#[cfg(all(test, feature = "flutter"))]
mod flutter_tests {
    use super::*;
    use crate::flutter::FlutterCallbacks;
    use chrono::Local;
    use iroh::SecretKey;
    use tokio::sync::Semaphore;

    /// A contact sends a file and a message, then hangs up. Dart is still saving the
    /// file when the message and the end of the call arrive.
    #[tokio::test]
    async fn a_message_reaches_dart_before_the_end_of_its_call() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let disk = Arc::new(Semaphore::new(0));
        let (chats, states, saving) = (heard.clone(), heard.clone(), disk.clone());
        let events = FrontendEvents::new(Arc::new(FlutterCallbacks::new(
            |_| Box::pin(async { Ok(false) }),
            move |state| {
                states.lock().unwrap().push(format!("{state:?}"));
                Box::pin(async { Ok(()) })
            },
            |_| Box::pin(async { Ok(()) }),
            |_| Box::pin(async { Ok(()) }),
            move |message: ChatMessage| {
                chats.lock().unwrap().push(message.text);
                let saving = saving.clone();
                Box::pin(async move {
                    let _saved = saving.acquire().await?;
                    Ok(())
                })
            },
            |_| Box::pin(async { Ok(()) }),
            |_| Box::pin(async { Ok(()) }),
        )));
        let backlog = ChatBacklog::default();
        let receiver = SecretKey::generate().public();
        for text in ["here are the scans", "the diagnosis is on page two"] {
            events.chat(
                &backlog,
                ChatMessage {
                    text: text.to_string(),
                    receiver,
                    timestamp: Local::now(),
                    attachments: Vec::new(),
                },
            );
        }
        events.call_state(CallState::CallEnded(String::new(), true));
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
