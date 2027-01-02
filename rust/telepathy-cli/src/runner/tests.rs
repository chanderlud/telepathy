use super::replies::{send_ack_ok, spawn_event_forwarder};
use crate::frontend::Hub;
use crate::protocol::{Event, OutputLine};
use serde_json::{Value, json};
use std::time::Duration;
use telepathy_core::types::{
    CallState, ChatFile, CoreEvent, IncomingCall, ReceivedChat, SessionStatus, Statistics,
    VideoLifecycleEvent, VideoPhase, VideoRole, VideoSessionId, VideoSessionIdentity, VideoSource,
    VideoTerminalReason,
};
use tokio::sync::mpsc::unbounded_channel;
use tokio::time::timeout;

// Real iroh peer ids captured from system-test transcripts.
const BOB_PEER: &str = "5a1f11ff1b2d254f0da4a8902b93356f5cea041fdd89c662adb9ccdb3e66e01b";
const CAROL_PEER: &str = "d51fd0c05f26fa8c107bd70ca8c530a20bf549350a4c214776e8cc941d194fba";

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

    // Answered when its line is written, which this test does not wait for.
    tokio::spawn(on_event(CoreEvent::Call {
        call_id: 3,
        state: CallState::Connected,
    }));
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
                members: Vec::new(),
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

/// The core holds back the next status of a peer, the next state of a room member and the
/// fourth prompt until the handler of the one before answers.
#[tokio::test]
async fn stalled_output_holds_back_statuses_room_states_and_prompts() {
    let connected = SessionStatus::Connected {
        relayed: true,
        remote_address: "203.0.113.7:4433".to_string(),
    };
    let statuses = [
        SessionStatus::Connecting,
        connected,
        SessionStatus::Inactive,
        SessionStatus::Unknown,
    ];
    let room_states = [
        CallState::RoomJoin(CAROL_PEER.to_string()),
        CallState::RoomLeave(CAROL_PEER.to_string()),
        CallState::RoomJoin(CAROL_PEER.to_string()),
    ];
    let prompts = [(7, Some(vec![1, 2, 3])), (8, None), (9, Some(Vec::new()))];

    let written_statuses = deliver_to_stalled_output(
        statuses
            .into_iter()
            .map(|status| CoreEvent::Session {
                peer_id: BOB_PEER.to_string(),
                status,
            })
            .collect(),
    )
    .await;
    let written_states = deliver_to_stalled_output(
        room_states
            .into_iter()
            .map(|state| CoreEvent::Call { call_id: 4, state })
            .collect(),
    )
    .await;
    let written_prompts = deliver_to_stalled_output(
        prompts
            .into_iter()
            .map(|(prompt_id, ringtone)| {
                CoreEvent::IncomingCall(IncomingCall {
                    prompt_id,
                    peer_id: BOB_PEER.to_string(),
                    ringtone,
                })
            })
            .collect(),
    )
    .await;

    let status = |status: Value| json!({"kind": "event", "type": "session_status", "peer": BOB_PEER, "status": status});
    assert_eq!(
        written_statuses,
        [
            status(json!("Connecting")),
            status(json!({"Connected": {"relayed": true, "remote_address": "203.0.113.7:4433"}})),
            status(json!("Inactive")),
            status(json!("Unknown")),
        ]
    );
    let state = |state: &str| json!({"kind": "event", "type": "call_state", "call_id": 4, "state": {state: CAROL_PEER}});
    assert_eq!(
        written_states,
        [state("RoomJoin"), state("RoomLeave"), state("RoomJoin")]
    );
    let prompt = |id: &str, has_ringtone: bool| json!({"kind": "event", "type": "accept_call_prompt", "request_id": id, "contact_id": BOB_PEER, "has_ringtone": has_ringtone});
    assert_eq!(
        written_prompts,
        [prompt("7", true), prompt("8", false), prompt("9", true)]
    );
}

/// What waits for an unanswered event is for the core to decide. The CLI queues every
/// line at once, so the order stays the core's, and a reply to a command waits for none.
#[tokio::test]
async fn an_event_nobody_has_read_delays_no_line_behind_it() {
    let (event_tx, event_rx) = unbounded_channel();
    let (output_tx, mut output) = unbounded_channel();
    let hub = Hub::new(event_tx);
    let on_event = hub.event_handler();
    let (_stop, _forwarder) = spawn_event_forwarder(event_rx, output_tx.clone());
    let events = [
        CoreEvent::Session {
            peer_id: BOB_PEER.to_string(),
            status: SessionStatus::Inactive,
        },
        CoreEvent::Session {
            peer_id: CAROL_PEER.to_string(),
            status: SessionStatus::Connecting,
        },
        CoreEvent::IncomingCall(IncomingCall {
            prompt_id: 7,
            peer_id: CAROL_PEER.to_string(),
            ringtone: None,
        }),
        CoreEvent::IncomingCallClosed { prompt_id: 7 },
        CoreEvent::Call {
            call_id: 8,
            state: CallState::Waiting,
        },
    ];

    let mut unread = Vec::new();
    let mut deliveries = Vec::new();
    for event in events {
        deliveries.push(tokio::spawn(on_event(event)));
        let line = timeout(Duration::from_secs(5), output.recv())
            .await
            .expect("the event is queued behind the unread ones")
            .expect("the output is open");
        unread.push(line);
    }
    send_ack_ok(&output_tx, "hang-up-7".to_string());
    let ack = timeout(Duration::from_secs(5), output.recv()).await;

    assert!(
        matches!(&ack, Ok(Some(OutputLine::Ack { id, ok: true, .. })) if id == "hang-up-7"),
        "an acknowledgement must not wait for the unread events, got {ack:?}"
    );
    let kinds: Vec<_> = unread
        .iter()
        .map(|line| serde_json::to_value(line).expect("the line serializes")["type"].clone())
        .collect();
    assert_eq!(
        kinds,
        [
            "session_status",
            "session_status",
            "accept_call_prompt",
            "accept_call_canceled",
            "call_state"
        ]
    );
    // Dropped one at a time, as the writer drops a written line.
    for (line, delivery) in unread.into_iter().zip(deliveries) {
        drop(line);
        timeout(Duration::from_secs(5), delivery)
            .await
            .expect("the event is answered once its line is written")
            .expect("the delivery ran")
            .expect("the handler succeeded");
    }
}
