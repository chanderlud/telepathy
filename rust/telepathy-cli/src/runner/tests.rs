use super::{send_ack_ok, spawn_event_forwarder};
use crate::callbacks::Hub;
use crate::events::Event;
use crate::output::OutputLine;
use serde_json::Value;
use std::time::Duration;
use telepathy_core::types::{
    CallState, ChatFile, CoreEvent, ReceivedChat, Statistics, VideoLifecycleEvent, VideoPhase,
    VideoRole, VideoSessionId, VideoSessionIdentity, VideoSource, VideoTerminalReason,
};
use tokio::sync::mpsc::unbounded_channel;
use tokio::time::timeout;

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

fn video_event(session: u8, phase: VideoPhase, ended: Option<VideoTerminalReason>) -> CoreEvent {
    CoreEvent::Video(VideoLifecycleEvent {
        identity: VideoSessionIdentity {
            peer_id: "d8f8e38461a0f93fa52ea93ad61734b64b8c7b94348d3044162f63c48a8c1d11".into(),
            session_id: VideoSessionId([session; 16]),
        },
        role: VideoRole::Receiver,
        source: VideoSource::Display,
        phase,
        terminal_reason: ended,
    })
}

/// Delivers `events` with nobody reading the output, then reads the lines one at a time.
/// Fails if the core gets an answer for more than the event whose line is waiting.
async fn deliver_to_stalled_output(events: Vec<CoreEvent>) -> Vec<Value> {
    let (event_tx, event_rx) = unbounded_channel();
    let (output_tx, mut output) = unbounded_channel();
    let hub = Hub::new(event_tx);
    let (_stop, _forwarder) = spawn_event_forwarder(event_rx, output_tx);
    let count = events.len();

    let mut deliveries = tokio::spawn({
        let on_event = hub.event_handler();
        async move {
            for event in events {
                on_event(event).await.unwrap();
            }
        }
    });
    let first = output.recv().await.expect("the first event is printed");
    assert!(
        timeout(Duration::from_millis(500), &mut deliveries)
            .await
            .is_err(),
        "the core was told that events nobody has read were delivered"
    );
    let mut written = vec![serde_json::to_value(&first).expect("the line serializes")];
    // Dropped here, as the writer drops a written line.
    drop(first);
    while written.len() < count {
        let line = timeout(Duration::from_secs(5), output.recv())
            .await
            .expect("the next event is printed")
            .expect("the output is open");
        written.push(serde_json::to_value(&line).expect("the line serializes"));
    }
    timeout(Duration::from_secs(5), deliveries)
        .await
        .expect("every event is answered once its line is written")
        .expect("the deliveries ran");
    written
}

/// The core counts a chat message until its handler answers, so with nobody reading
/// the output only one message may leave that count.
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

/// The core holds back one statistics sample until its handler answers.
#[tokio::test]
async fn stalled_output_holds_back_statistics() {
    let samples = (0..5)
        .map(|latency| {
            CoreEvent::Statistics(Statistics {
                input_level: 0.25,
                output_level: 0.5,
                latency,
                upload_bandwidth: 48_000,
                download_bandwidth: 51_000,
                loss: 0,
            })
        })
        .collect();

    let written = deliver_to_stalled_output(samples).await;

    let latencies: Vec<_> = written
        .iter()
        .map(|line| (line["type"].as_str(), line["latency"].as_u64()))
        .collect();
    let expected: Vec<_> = (0..5)
        .map(|latency| (Some("statistics"), Some(latency)))
        .collect();
    assert_eq!(latencies, expected);
}

/// The core holds back one event of a video session until its handler answers.
#[tokio::test]
async fn stalled_output_holds_back_video_events() {
    let events = vec![
        video_event(1, VideoPhase::Active, None),
        video_event(1, VideoPhase::Terminal, Some(VideoTerminalReason::Stopped)),
        video_event(2, VideoPhase::Active, None),
    ];

    let written = deliver_to_stalled_output(events).await;

    let phases: Vec<_> = written
        .iter()
        .map(|line| {
            let event = &line["event"];
            (
                event["identity"]["session_id"][0].as_u64(),
                event["phase"].as_str(),
            )
        })
        .collect();
    assert_eq!(
        phases,
        [
            (Some(1), Some("Active")),
            (Some(1), Some("Terminal")),
            (Some(2), Some("Active"))
        ]
    );
}
