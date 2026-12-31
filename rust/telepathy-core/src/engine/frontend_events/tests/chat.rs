use crate::engine::SESSION_MAX_FRAME_LENGTH;
use crate::engine::call::slot::CallId;
use crate::engine::frontend_events::chat_backlog::{
    MAX_UNANSWERED_CHAT_BYTES, MAX_UNANSWERED_CHAT_MESSAGES,
};
use crate::engine::frontend_events::{ChatBacklog, FrontendEvents};
#[cfg(feature = "flutter")]
use crate::flutter::frontend_handler;
use crate::types::{CallState, ChatFile, ChatMessage, CoreEvent, ReceivedChat};
#[cfg(feature = "flutter")]
use chrono::Local;
use iroh::SecretKey;
use std::sync::Arc;
#[cfg(feature = "flutter")]
use std::sync::Mutex as StdMutex;
use tokio::sync::Semaphore;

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
