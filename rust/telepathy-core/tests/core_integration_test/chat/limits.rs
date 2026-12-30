use super::{RecordedChat, build_chat_client, named, recorded, texts};
use crate::harness::{
    ClientHarness, EventLog, Observed, ScriptedAttachment, ScriptedControl, ScriptedFrame,
    ScriptedPeer, init_test_tracing, shared_relay_map, wait_for_connected,
};
use iroh::SecretKey;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CodecConfig, Contact, ReceivedChat};

/// The largest text, attachment count and attachment name one message can have
/// (`call::chat`).
const MAX_TEXT_LENGTH: usize = 64 * 1024;

const MAX_ATTACHMENTS: usize = 50;

const MAX_ATTACHMENT_NAME_LENGTH: usize = 1024;

/// User-facing text of `ErrorKind::ChatOverLimits`.
const CHAT_OVER_LIMITS: &str =
    "The message or an attachment name is too long, or it has too many attachments";

/// A real client in a call with a scripted peer that it called.
struct ScriptedChat {
    client: ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    contact: Contact,
    peer: ScriptedPeer,
    texts: EventLog<RecordedChat>,
    received: Arc<Mutex<Vec<ReceivedChat>>>,
}

impl ScriptedChat {
    async fn connected() -> Self {
        init_test_tracing();
        // The client also dials its contact. Sorting it last keeps the scripted
        // peer's connection when the two collide.
        let (client_key, peer_key) = loop {
            let keys = (SecretKey::generate(), SecretKey::generate());
            if keys.0.public() > keys.1.public() {
                break keys;
            }
        };
        let client_id = client_key.public();
        let contact =
            Contact::new("Nguyễn Thị Minh".into(), peer_key.public().to_string()).unwrap();
        let states = Arc::new(Mutex::new(Vec::new()));
        let texts = EventLog::default();
        let received = Arc::new(Mutex::new(Vec::new()));
        let client = build_chat_client(
            client_key,
            vec![contact.clone()],
            &CodecConfig::new(true, true, 5.0),
            states.clone(),
            {
                let texts = texts.clone();
                let received = Arc::clone(&received);
                move |message: ReceivedChat| -> Observed {
                    let mut received = received.lock().unwrap();
                    received.push(message);
                    texts.record(recorded(received.last().unwrap()));
                    Box::pin(async {})
                }
            },
        )
        .await;
        let mut peer = ScriptedPeer::dial(shared_relay_map(), peer_key, client_id).await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        while client
            .telepathy
            .session_id(&contact.get_peer_id())
            .await
            .is_none()
        {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the client never admitted the peer's session"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        client
            .telepathy
            .start_call(&contact)
            .await
            .expect("the client calls the peer");
        peer.accept_call().await;
        wait_for_connected(&states, "the client's call").await;
        Self {
            client,
            contact,
            peer,
            texts,
            received,
        }
    }

    /// Sends `message` from the peer and then an ordinary one, which must be
    /// the only one the client's frontend receives.
    async fn expect_dropped(mut self, message: ScriptedControl) {
        let ordinary = "Bis gleich 👋";
        self.peer.send(message).await;
        self.peer
            .send(ScriptedControl::Chat {
                text: ordinary.into(),
                attachments: vec![],
            })
            .await;

        // Messages arrive in order, so the first one was handled by now.
        assert!(self.texts.wait_for_len(1).await, "the call continues");
        let lengths: Vec<_> = texts(&self.texts).iter().map(String::len).collect();
        assert_eq!(lengths, [ordinary.len()], "only the ordinary message");
        assert_eq!(
            self.client.telepathy.call_slot().current(),
            CallSlotState::ActiveDirect
        );
        self.finish().await;
    }

    async fn finish(self) {
        self.client.telepathy.end_call().await;
        self.peer.close();
        self.client.telepathy.shutdown().await;
    }
}

/// `length` bytes of text that needs three bytes for most characters.
fn text_of_length(length: usize) -> String {
    let text = "語".repeat(length / 3) + &"x".repeat(length % 3);
    assert_eq!(text.len(), length);
    text
}

#[tokio::test(flavor = "multi_thread")]
async fn received_text_over_the_limit_is_dropped() {
    let chat = ScriptedChat::connected().await;

    chat.expect_dropped(ScriptedControl::Chat {
        text: text_of_length(MAX_TEXT_LENGTH + 1),
        attachments: vec![],
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_received_message_with_too_many_attachments_is_dropped() {
    let chat = ScriptedChat::connected().await;
    let empty = ScriptedAttachment {
        name: String::new(),
        data: vec![],
    };

    chat.expect_dropped(ScriptedControl::Chat {
        text: "Fotos vom Wochenende".into(),
        attachments: vec![empty; MAX_ATTACHMENTS + 1],
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_received_attachment_name_over_the_limit_drops_the_message() {
    let chat = ScriptedChat::connected().await;

    chat.expect_dropped(ScriptedControl::Chat {
        text: "Die Noten".into(),
        attachments: vec![
            ScriptedAttachment {
                name: "noten.pdf".into(),
                data: b"%PDF".to_vec(),
            },
            ScriptedAttachment {
                name: text_of_length(MAX_ATTACHMENT_NAME_LENGTH + 1),
                data: vec![],
            },
        ],
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sending_a_message_over_a_limit_fails_and_keeps_its_attachments() {
    let mut chat = ScriptedChat::connected().await;
    let attachment = |name: &str| (name.to_string(), vec![0x25, 0x50, 0x44, 0x46]);
    let over_limits = [
        (
            text_of_length(MAX_TEXT_LENGTH + 1),
            vec![attachment("noten.pdf")],
        ),
        (
            "Fotos vom Wochenende".to_string(),
            vec![attachment("strand.jpg"); MAX_ATTACHMENTS + 1],
        ),
        (
            "Die Noten".to_string(),
            vec![attachment(&text_of_length(MAX_ATTACHMENT_NAME_LENGTH + 1))],
        ),
    ];

    for (text, attachments) in over_limits {
        let mut message =
            chat.client
                .telepathy
                .build_chat(&chat.contact, text, attachments.clone());
        let sent = chat.client.telepathy.send_chat(&mut message).await;

        assert_eq!(
            sent.map_err(|error| error.to_string()),
            Err(CHAT_OVER_LIMITS.to_string())
        );
        assert_eq!(message.attachments(), attachments);
    }

    let mut ordinary = chat
        .client
        .telepathy
        .build_chat(&chat.contact, "Kürzer 🙂".into(), vec![]);
    chat.client
        .telepathy
        .send_chat(&mut ordinary)
        .await
        .unwrap();
    assert_eq!(
        chat.peer.next_frame().await,
        ScriptedFrame::Chat("Kürzer 🙂".into()),
        "none of the refused messages reached the peer"
    );
    chat.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_at_every_limit_is_sent_and_received() {
    let mut chat = ScriptedChat::connected().await;
    let text = text_of_length(MAX_TEXT_LENGTH);
    let name = text_of_length(MAX_ATTACHMENT_NAME_LENGTH);
    let attachments = vec![(name.clone(), vec![0x89, 0x50]); MAX_ATTACHMENTS];

    let mut message =
        chat.client
            .telepathy
            .build_chat(&chat.contact, text.clone(), attachments.clone());
    chat.client
        .telepathy
        .send_chat(&mut message)
        .await
        .expect("a message at the limits is accepted");
    assert_eq!(
        chat.peer.next_frame().await,
        ScriptedFrame::Chat(text.clone())
    );

    let attachment = ScriptedAttachment {
        name,
        data: vec![0x89, 0x50],
    };
    chat.peer
        .send(ScriptedControl::Chat {
            text: text.clone(),
            attachments: vec![attachment; MAX_ATTACHMENTS],
        })
        .await;
    assert!(chat.texts.wait_for_len(1).await);
    {
        let received = chat.received.lock().unwrap();
        assert_eq!(received[0].text, text);
        assert_eq!(named(received[0].attachments.iter()), attachments);
    }
    chat.finish().await;
}
