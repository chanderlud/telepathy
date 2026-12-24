use super::{send_ack_ok, spawn_event_forwarder};
use crate::callbacks::Hub;
use crate::events::Event;
use crate::output::OutputLine;
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::callbacks::CoreCallbacks;
use telepathy_core::native::NativeTelepathy;
use telepathy_core::types::{
    CallState, ChatMessage, CodecConfig, Contact, NetworkConfig, ScreenshareConfig,
};
use tokio::sync::mpsc::unbounded_channel;
use tokio::time::timeout;

fn chat_messages(hub: &Hub, count: usize) -> Vec<ChatMessage> {
    let network = NetworkConfig::new(0, vec!["127.0.0.1".to_string()], None, None, None, None)
        .expect("network config");
    let telepathy = NativeTelepathy::with_host(
        MockAudioHost::<MockAudioInput, MockAudioOutput>::default(),
        &network,
        &ScreenshareConfig::default(),
        &CodecConfig::new(true, true, 5.0),
        hub.build_callbacks(),
    );
    let sender = Contact::new(
        "Ngozi Adébáyò".to_string(),
        "0101010101010101010101010101010101010101010101010101010101010101".to_string(),
    )
    .expect("contact");
    (0..count)
        .map(|number| {
            telepathy.build_chat(
                &sender,
                format!("Foto {number} 📷"),
                vec![("photo.jpg".to_string(), vec![0xff; 64 * 1024])],
            )
        })
        .collect()
}

/// The core counts a chat message until its callback answers. With nobody
/// reading the output, only one message may leave that count, while everything
/// else the CLI prints keeps moving.
#[tokio::test]
async fn stalled_chat_output_holds_back_chat_and_nothing_else() {
    let (event_tx, event_rx) = unbounded_channel();
    let (output_tx, mut output) = unbounded_channel();
    let hub = Hub::new(event_tx);
    let callbacks = hub.build_callbacks();
    let messages = chat_messages(&hub, 5);
    let (_stop, _forwarder) = spawn_event_forwarder(event_rx, output_tx.clone());

    let mut deliveries = tokio::spawn({
        let callbacks = hub.build_callbacks();
        async move {
            for message in messages {
                callbacks.message_received(message).await;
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

    callbacks.call_state(CallState::Connected).await;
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
                Some(OutputLine::Event { event: Event::MessageReceived { message, .. } })
                    if message.text == format!("Foto {number} 📷")
            ),
            "message {number} is out of order: {written:?}"
        );
    }
}
