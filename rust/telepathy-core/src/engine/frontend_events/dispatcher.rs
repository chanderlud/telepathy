//! The task that hands every event to the frontend in emission order.

use super::backlog::{Backlog, Place, Subject};
use super::chat_backlog::ChatCharge;
use super::{EventHandler, Observation};
use crate::types::CoreEvent;
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use std::future::{Future, pending, poll_fn};
use std::pin::Pin;
use std::sync::Arc;
use std::task::Poll;
use tokio::select;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use tracing::error;

type Delivery = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Resolves with the place it had in the [`Backlog`], if any.
type StartedDelivery = Pin<Box<dyn Future<Output = Option<Place>> + Send>>;
pub(super) type Dispatcher = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

pub(super) enum Dispatch {
    Deliver(Message),
    Flush(oneshot::Sender<()>),
}

pub(super) struct Message {
    pub(super) observation: Observation,
    pub(super) answered: Option<oneshot::Sender<()>>,
    /// Hears of a handler that failed.
    pub(super) failed: Option<oneshot::Sender<()>>,
    pub(super) cancellation: Option<CancellationToken>,
    pub(super) charge: Option<ChatCharge>,
    pub(super) subject: Option<Subject>,
}

pub(super) async fn dispatch(on_event: EventHandler, mut receiver: UnboundedReceiver<Dispatch>) {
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
