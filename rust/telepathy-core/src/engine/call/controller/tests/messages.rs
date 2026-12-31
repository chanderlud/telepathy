//! What a message of either side does to a running call.

use super::scripted_call::{ACCEPTED_OFFER, DirectCall, hello, video_control, write_message};
use crate::engine::call::port::CALL_CHAT_CAPACITY;
use crate::engine::session::messages::{GoodbyeReason, ProtocolMessage};
use crate::engine::tests::display;
use crate::engine::video::call::tests::from_newer_peer;
use crate::engine::video::{VideoControl, VideoMessage, VideoRejectReason, VideoSessionId};
use bytes::Bytes;
use futures_util::SinkExt;
use speedy::Writable;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::timeout;

/// Captures what the controller logs, which it does on the session's task.
#[derive(Clone, Default)]
struct CapturedLog(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for CapturedLog {
    fn write(&mut self, record: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(record);
        Ok(record.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn newer_video_offer_is_rejected_without_ending_the_call() {
    let mut call = DirectCall::connect(None).await;
    let session_id = VideoSessionId::new();
    let offer = VideoControl::offer(session_id, display(2560, 1440));
    call.send
        .send(Bytes::from(from_newer_peer(offer)))
        .await
        .unwrap();

    let rejected = call.expect(video_control).await;

    assert_eq!(
        rejected,
        VideoControl::reject(session_id, VideoRejectReason::UnsupportedRevision)
    );
    let text = "Still here — ✓ après la vidéo";
    call.send_chat(text).await;
    let received = call
        .expect(|message| match message {
            ProtocolMessage::Chat { text, .. } => Some(text),
            _ => None,
        })
        .await;
    assert_eq!(received, text);
    call.finish().await;
}

/// The caller can hang up while the callee's `HelloAck` is still in flight.
#[tokio::test(flavor = "multi_thread")]
async fn withdrawing_the_answered_offer_ends_the_call() {
    let mut call = DirectCall::connect(None).await;

    write_message(
        &mut call.send,
        &ProtocolMessage::Withdraw {
            offer_id: 0x51c0_7e2a_d4f9_0b36,
        },
    )
    .await
    .unwrap();
    // The controller handles messages in order, so a reply to this video offer
    // shows that the unrelated withdrawal left the call running.
    let session_id = VideoSessionId::new();
    let offer = VideoControl::offer(session_id, display(1920, 1080));
    call.send
        .send(Bytes::from(from_newer_peer(offer)))
        .await
        .unwrap();
    assert_eq!(
        call.expect(video_control).await,
        VideoControl::reject(session_id, VideoRejectReason::UnsupportedRevision)
    );

    write_message(
        &mut call.send,
        &ProtocolMessage::Withdraw {
            offer_id: ACCEPTED_OFFER,
        },
    )
    .await
    .unwrap();
    // The withdrawn call released the slot without a goodbye (`expect` fails on
    // one), so the session answers the peer's next offer.
    let next_offer = 0x2f6d_93a1_08ce_b475;
    write_message(&mut call.send, &hello(next_offer))
        .await
        .unwrap();
    let answered = call
        .expect(|message| match message {
            ProtocolMessage::HelloAck { offer_id, .. } => Some(offer_id),
            _ => None,
        })
        .await;
    assert_eq!(answered, next_offer);
    call.finish().await;
}

/// A contact can send messages the call does not expect for as long as the
/// call lasts, each as large as a frame.
#[tokio::test(flavor = "multi_thread")]
async fn an_unexpected_call_message_is_logged_without_its_payload() {
    let log = CapturedLog::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::set_global_default(subscriber)
        .expect("nextest runs each test in its own process");
    let mut call = DirectCall::connect(None).await;

    let mut offer = hello(0x3c80_e5b7_196a_d24f);
    if let ProtocolMessage::Hello { ringtone, .. } = &mut offer {
        *ringtone = Some(vec![0x5a; 1024 * 1024]);
    }
    write_message(&mut call.send, &offer).await.unwrap();
    // The controller handles messages in order, so its reply to this video offer
    // follows the record.
    let session_id = VideoSessionId::new();
    let video_offer = VideoControl::offer(session_id, display(1920, 1080));
    call.send
        .send(Bytes::from(from_newer_peer(video_offer)))
        .await
        .unwrap();
    call.expect(video_control).await;

    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    let record = log
        .lines()
        .find(|line| line.contains("call_controller_unexpected_message"))
        .expect("the unexpected message is logged");
    assert!(record.len() < 1024, "the record has {} bytes", record.len());
    call.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn incoming_share_and_queued_chat_both_progress_in_a_direct_call() {
    let release = Arc::new(Notify::new());
    let mut call = DirectCall::connect(Some(Arc::clone(&release))).await;
    let session_id = VideoSessionId::new();
    let offer = VideoControl::offer(session_id, display(1280, 720));
    write_message(&mut call.send, &ProtocolMessage::video(offer))
        .await
        .unwrap();

    // Queue ordinary app sends while the frontend's Connected callback is pending.
    let capacity = CALL_CHAT_CAPACITY;
    for index in 0..capacity {
        call.send_chat(&format!("Page {index} of the score")).await;
    }
    release.notify_one();

    let mut chat = Vec::new();
    let mut replied = false;
    while !replied || chat.len() < capacity {
        match call
            .expect(|message| match message {
                ProtocolMessage::Video { .. } | ProtocolMessage::Chat { .. } => Some(message),
                _ => None,
            })
            .await
        {
            ProtocolMessage::Video { envelope } => {
                let reply = envelope.open().unwrap();
                assert_eq!(reply.session_id(), session_id);
                assert!(matches!(
                    reply.message(),
                    VideoMessage::Ready | VideoMessage::Reject(_)
                ));
                replied = true;
            }
            ProtocolMessage::Chat { text, .. } => chat.push(text),
            _ => unreachable!(),
        }
    }
    assert_eq!(
        chat,
        (0..capacity)
            .map(|index| format!("Page {index} of the score"))
            .collect::<Vec<_>>()
    );
    call.finish().await;
}

/// Both messages arrive at once, so on one thread the controller can end the call before
/// the frontend is given the chat message.
#[tokio::test]
async fn a_chat_followed_at_once_by_a_goodbye_is_delivered() {
    let mut call = DirectCall::connect(None).await;
    let text = "Bis morgen — je t'appelle 👋";
    let chat = ProtocolMessage::Chat {
        text: text.into(),
        attachments: Vec::new(),
    };
    let goodbye = ProtocolMessage::Goodbye {
        reason: GoodbyeReason::None,
    };
    for message in [chat, goodbye] {
        let frame = Bytes::from(message.write_to_vec().unwrap());
        call.send.feed(frame).await.unwrap();
    }
    SinkExt::<Bytes>::flush(&mut call.send).await.unwrap();

    let delivered = timeout(Duration::from_secs(10), call.chats.recv())
        .await
        .expect("the message reaches the frontend although its call has ended");
    assert_eq!(delivered.as_deref(), Some(text));
    call.close().await;
}
