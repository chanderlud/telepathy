//! Ordered delivery of frontend events that never makes the emitter wait, so that a
//! frontend that stops answering delays neither later events nor any teardown.
mod backlog;
mod chat_backlog;
mod dispatcher;

pub(crate) use chat_backlog::ChatBacklog;

use crate::engine::call::slot::CallId;
use crate::engine::runtime::spawn_task;
use crate::types::{
    CallState, ChatFile, ChatMessage, CoreEvent, IncomingCall, ManagerState, ReceivedChat,
    SessionStatus, Statistics, VideoLifecycleEvent,
};
use backlog::Subject;
use chat_backlog::ChatCharge;
use dispatcher::{Dispatch, Dispatcher, Message, dispatch};
use iroh::PublicKey;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

/// Why a frontend handler failed. It costs the one event it was called for.
pub type EventError = Box<dyn std::error::Error + Send + Sync>;

/// The frontend's answer to one event: the future completes once the event
/// was handled. A prompt the frontend could not show is declined by the core.
pub type EventAnswer = Pin<Box<dyn Future<Output = Result<(), EventError>> + Send>>;

/// Delivers one event to the frontend. Called in emission order from one task.
pub type EventHandler = Arc<dyn Fn(CoreEvent) -> EventAnswer + Send + Sync>;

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

/// Delivers frontend observations from one dispatcher task. Each callback is called and
/// polled once in emission order, which is when the Flutter binding posts the message to
/// Dart, where it stays until Dart runs. A callback the frontend never answers delays nothing
/// but what a peer could otherwise repeat without end:
///
/// - The next session status of a peer, and the next state of a room member, waits for the
///   answer to the one before. A newer one replaces it meanwhile. A status emitted with
///   [`Self::emit_and_wait`] never waits and holds nothing back.
/// - A prompt waits while `MAX_UNANSWERED_PROMPTS` are unanswered. It is dropped if its call ends.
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

struct Inner {
    sender: UnboundedSender<Dispatch>,
    /// The dispatcher until its first use. The Flutter constructor is synchronous and can
    /// run without an async runtime, so the first emission spawns the task.
    unstarted: Mutex<Option<Dispatcher>>,
    waiting_video_events: Arc<AtomicUsize>,
}

#[cfg(test)]
pub(crate) mod tests;
