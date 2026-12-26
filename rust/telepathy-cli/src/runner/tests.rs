use super::{send_ack_ok, spawn_event_forwarder};
use crate::callbacks::Hub;
use crate::events::Event;
use crate::output::OutputLine;
use std::time::Duration;
use telepathy_core::types::{CallState, ChatFile, CoreEvent, ReceivedChat};
use tokio::sync::mpsc::unbounded_channel;
use tokio::time::timeout;

/// `count` chat events from Ngozi, each with a photo, as the core delivers them.
fn chat_messages(count: usize) -> Vec<ReceivedChat> {
    (0..count)
        .map(|number| ReceivedChat {
            call_id: 3,
            peer_id: "0101010101010101010101010101010101010101010101010101010101010101".to_string(),
            text: format!("Foto {number} 📷"),
            time: "09:41".to_string(),
            attachments: vec![ChatFile {
                name: "photo.jpg".to_string(),
                data: vec![0xff; 64 * 1024],
            }],
        })
        .collect()
}

/// The core counts a chat message until its handler answers. With nobody
/// reading the output, only one message may leave that count, while everything
/// else the CLI prints keeps moving.
#[tokio::test]
async fn stalled_chat_output_holds_back_chat_and_nothing_else() {
    let (event_tx, event_rx) = unbounded_channel();
    let (output_tx, mut output) = unbounded_channel();
    let hub = Hub::new(event_tx);
    let on_event = hub.event_handler();
    let messages = chat_messages(5);
    let (_stop, _forwarder) = spawn_event_forwarder(event_rx, output_tx.clone());

    let mut deliveries = tokio::spawn({
        let on_event = hub.event_handler();
        async move {
            for message in messages {
                on_event(CoreEvent::Chat(message)).await.unwrap();
            }
        }
    });
    let mut line = output.recv().await;
    assert!(
        timeout(Duration::from_millis(500), &mut deliveries)
            .await
            .is_err(),
        "the core was told that messages nobody has read were delivered"
    );

    on_event(CoreEvent::Call {
        call_id: 3,
        state: CallState::Connected,
    })
    .await
    .unwrap();
    let event = timeout(Duration::from_secs(5), output.recv()).await;
    assert!(
        matches!(
            event,
            Ok(Some(OutputLine::Event {
                event: Event::CallState { .. }
            }))
        ),
        "a call state must pass the waiting chat, got {event:?}"
    );
    send_ack_ok(&output_tx, "hang-up-7".to_string());
    let ack = timeout(Duration::from_secs(5), output.recv()).await;
    assert!(
        matches!(&ack, Ok(Some(OutputLine::Ack { id, ok: true, .. })) if id == "hang-up-7"),
        "an acknowledgement must pass the waiting chat, got {ack:?}"
    );

    // The reader returns: every message is printed, in the order it was sent.
    for number in 0..5 {
        if number > 0 {
            line = timeout(Duration::from_secs(5), output.recv())
                .await
                .expect("the next message is printed");
        }
        // Dropped at the end of this turn, as the writer drops a written line.
        let written = line.take();
        assert!(
            matches!(
                &written,
                Some(OutputLine::Event { event: Event::MessageReceived { text, .. } })
                    if *text == format!("Foto {number} 📷")
            ),
            "message {number} is out of order: {written:?}"
        );
    }
}
