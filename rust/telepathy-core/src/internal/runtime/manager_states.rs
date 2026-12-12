//! Ordered, non-blocking delivery of `ManagerState` callbacks.
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::runtime::spawn_task;
use crate::types::ManagerState;
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use std::future::{pending, poll_fn};
use std::sync::Arc;
use std::task::Poll;
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

/// Delivers the manager's `ManagerState` callbacks from one dispatcher task.
///
/// The frontend treats the manager state as a level, so states must reach it in
/// emission order. Each state is *invoked* in that order: the callback is called
/// and its future polled once, which is when the Flutter binding posts the
/// message to Dart. Completion is tracked separately, so a callback the frontend
/// never answers delays neither later states nor the manager that emitted it.
#[derive(Clone)]
pub(crate) struct ManagerStates {
    sender: UnboundedSender<Dispatch>,
}

enum Dispatch {
    Deliver {
        state: ManagerState,
        answered: Option<oneshot::Sender<()>>,
        cancellation: Option<CancellationToken>,
    },
    Flush(oneshot::Sender<()>),
}

impl ManagerStates {
    /// Spawns the dispatcher. It exits once every `ManagerStates` handle is
    /// dropped and every delivery it started has been answered or abandoned.
    pub(crate) fn spawn<C>(callbacks: Arc<C>) -> Self
    where
        C: CoreCallbacks + Send + Sync + 'static,
    {
        let (sender, receiver) = unbounded_channel();
        spawn_task(dispatch(callbacks, receiver).in_current_span());
        Self { sender }
    }

    /// Delivers `state` without waiting for the frontend to answer.
    pub(crate) fn emit(&self, state: ManagerState) {
        self.send(state, None, None);
    }

    /// Delivers `state` without waiting for the frontend to answer, and abandons
    /// the callback once `cancellation` fires.
    pub(crate) fn emit_until(&self, state: ManagerState, cancellation: CancellationToken) {
        self.send(state, None, Some(cancellation));
    }

    /// Delivers `state`; the receiver resolves once the frontend has answered.
    /// Dropping the receiver abandons the callback.
    pub(crate) fn emit_and_wait(&self, state: ManagerState) -> oneshot::Receiver<()> {
        let (answered, receiver) = oneshot::channel();
        self.send(state, Some(answered), None);
        receiver
    }

    /// Resolves once every state emitted before this call has been invoked.
    /// Never waits for the frontend to answer.
    pub(crate) async fn flush_invocations(&self) {
        let (done, receiver) = oneshot::channel();
        if self.sender.send(Dispatch::Flush(done)).is_ok() {
            let _ = receiver.await;
        }
    }

    fn send(
        &self,
        state: ManagerState,
        answered: Option<oneshot::Sender<()>>,
        cancellation: Option<CancellationToken>,
    ) {
        // The dispatcher only stops after every handle (including this one) is
        // dropped, so the send cannot fail while `self` exists.
        let _ = self.sender.send(Dispatch::Deliver {
            state,
            answered,
            cancellation,
        });
    }
}

async fn dispatch<C>(callbacks: Arc<C>, mut receiver: UnboundedReceiver<Dispatch>)
where
    C: CoreCallbacks + Send + Sync + 'static,
{
    let mut in_flight = FuturesUnordered::new();
    loop {
        select! {
            biased;
            next = receiver.recv() => match next {
                Some(Dispatch::Deliver { state, answered, cancellation }) => {
                    let mut delivery = Box::pin(deliver(
                        callbacks.manager_state(state),
                        answered,
                        cancellation,
                    ));
                    // Poll once before taking the next state, so invocations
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
    // Let deliveries that are already invoked (such as the final `Stopped`) run
    // until the frontend answers; abandonable ones end with their cancellation.
    while in_flight.next().await.is_some() {}
}

async fn deliver(
    callback: impl Future<Output = ()>,
    mut answered: Option<oneshot::Sender<()>>,
    cancellation: Option<CancellationToken>,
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
    if completed && let Some(answered) = answered {
        let _ = answered.send(());
    }
}
