use crate::protocol::{Event, OutputLine};
use serde_json::Value;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

pub(super) fn spawn_event_forwarder(
    mut events: UnboundedReceiver<Event>,
    output_tx: UnboundedSender<OutputLine>,
) -> (oneshot::Sender<()>, JoinHandle<()>) {
    let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
    let handle = tokio::spawn(async move {
        loop {
            tokio::select! {
                event = events.recv() => match event {
                    Some(event) => send_event(&output_tx, event),
                    None => break,
                },
                _ = &mut stop_rx => {
                    while let Ok(event) = events.try_recv() {
                        send_event(&output_tx, event);
                    }
                    break;
                }
            }
        }
    });
    (stop_tx, handle)
}

pub(super) fn send_ack_ok(tx: &UnboundedSender<OutputLine>, id: String) {
    let _ = tx.send(OutputLine::Ack {
        id,
        ok: true,
        error: None,
    });
}

pub(super) fn send_ack_err(tx: &UnboundedSender<OutputLine>, id: String, error: String) {
    let _ = tx.send(OutputLine::Ack {
        id,
        ok: false,
        error: Some(error),
    });
}

pub(super) fn send_result(tx: &UnboundedSender<OutputLine>, id: String, data: Value) {
    let _ = tx.send(OutputLine::Result { id, data });
}

pub(super) fn send_event(tx: &UnboundedSender<OutputLine>, event: Event) {
    let _ = tx.send(OutputLine::Event { event });
}
