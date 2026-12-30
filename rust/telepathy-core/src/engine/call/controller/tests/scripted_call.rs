use crate::engine::call::slot::CallId;
use crate::engine::directory::DirectoryHandle;
use crate::engine::frontend_events::{EventAnswer, EventHandler};
use crate::engine::messages::{AudioHeader, ProtocolMessage};
use crate::engine::session::read_message;
use crate::engine::video::VideoControl;
use crate::engine::video::call::tests::iroh_pair;
use crate::engine::{Result, TelepathyHandle};
use crate::overlay::Overlay;
use crate::types::{CallState, CodecConfig, Contact, CoreEvent, NetworkConfig, ScreenshareConfig};
use bytes::Bytes;
use futures_util::SinkExt;
use iroh::endpoint::{Connection, RecvStream, SendStream, VarInt};
use speedy::Writable;
use std::sync::Arc;
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::timeout;
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};
use tokio_util::sync::CancellationToken;

/// The offer the scripted peer's call is accepted for.
pub(super) const ACCEPTED_OFFER: u64 = 0x9b2e_41d7_c03a_6f58;

type TestHandle = TelepathyHandle<MockAudioHost<MockAudioInput, MockAudioOutput>>;

/// A real direct call between a local core and a scripted remote peer.
pub(super) struct DirectCall {
    pub(super) handle: TestHandle,
    pub(super) contact: Contact,
    pub(super) client: iroh::Endpoint,
    server: iroh::Endpoint,
    outbound: Connection,
    pub(super) send: FramedWrite<SendStream, LengthDelimitedCodec>,
    pub(super) recv: FramedRead<RecvStream, LengthDelimitedCodec>,
    session: tokio::task::JoinHandle<Result<()>>,
    /// The text of every chat message the frontend was given.
    pub(super) chats: UnboundedReceiver<String>,
}

impl DirectCall {
    /// Connects and holds the local Connected callback until `release` is notified.
    pub(super) async fn connect(release: Option<Arc<Notify>>) -> Self {
        let (client, server, outbound, inbound) = iroh_pair().await;
        let contact = Contact::new("Søren Ødegård".into(), client.id().to_string()).unwrap();
        let connected = Arc::new(Notify::new());
        let (chat_sender, chats) = unbounded_channel();
        let (prompts, opened_prompts) = unbounded_channel();
        let on_connected = Arc::clone(&connected);
        let callbacks: EventHandler = Arc::new(move |event| match event {
            // The user accepts every offer; the handle answers once it exists.
            CoreEvent::IncomingCall(call) => {
                let _ = prompts.send(call.prompt_id);
                Box::pin(async { Ok(()) })
            }
            CoreEvent::Call { state, .. } => {
                let connected = Arc::clone(&on_connected);
                let release = release.clone();
                Box::pin(async move {
                    if matches!(state, CallState::Connected) {
                        connected.notify_one();
                        if let Some(release) = release {
                            release.notified().await;
                        }
                    }
                    Ok(())
                })
            }
            CoreEvent::Chat(message) => {
                let chat_sender = chat_sender.clone();
                Box::pin(async move {
                    let _ = chat_sender.send(message.text);
                    Ok(())
                })
            }
            _ => Box::pin(async { Ok(()) }) as EventAnswer,
        });
        let handle = TelepathyHandle::new(
            MockAudioHost::new(MockAudioInput::default(), 48_000, MockAudioOutput, 48_000),
            &NetworkConfig::default(),
            &ScreenshareConfig::default(),
            &Overlay::default(),
            &CodecConfig::new(false, false, 5.0),
            callbacks,
        );
        let call_slot = handle.call_slot.clone();
        tokio::spawn(async move {
            let mut opened_prompts = opened_prompts;
            while let Some(prompt_id) = opened_prompts.recv().await {
                call_slot.answer(CallId(prompt_id), true);
            }
        });
        handle
            .set_identity(
                &server.secret_key().to_bytes(),
                vec![contact.clone()],
                Vec::new(),
            )
            .await
            .unwrap();
        let sessions = handle.sessions.clone();
        let (directory, task) =
            DirectoryHandle::new(handle.call_slot.clone(), Arc::clone(&handle.audio));
        tokio::spawn(task.run());
        handle
            .directories
            .install(&directory, iroh::SecretKey::generate().public());
        let peer = client.id();
        let session = tokio::spawn(async move {
            sessions
                .initialize_session(
                    peer,
                    inbound,
                    None,
                    None,
                    None,
                    &CancellationToken::new(),
                    &CancellationToken::new(),
                    &directory,
                )
                .await
        });
        let (send, recv) = outbound.open_bi().await.unwrap();
        let frame = LengthDelimitedCodec::builder()
            .length_field_type::<u64>()
            .new_codec();
        let mut send = FramedWrite::new(send, frame.clone());
        let recv = FramedRead::new(recv, frame);
        write_message(&mut send, &hello(ACCEPTED_OFFER))
            .await
            .unwrap();
        timeout(Duration::from_secs(10), connected.notified())
            .await
            .expect("the local core accepts the scripted call");
        Self {
            handle,
            contact,
            client,
            server,
            outbound,
            send,
            recv,
            session,
            chats,
        }
    }

    /// Reads call messages until one matches, failing if the call ends first.
    pub(super) async fn expect<T>(
        &mut self,
        mut matches: impl FnMut(ProtocolMessage) -> Option<T>,
    ) -> T {
        timeout(Duration::from_secs(10), async {
            loop {
                let message = read_message(&mut self.recv)
                    .await
                    .expect("the call stays open");
                if let ProtocolMessage::Goodbye { reason } = message {
                    panic!("the call ended with {reason:?}");
                }
                if let Some(found) = matches(message) {
                    return found;
                }
            }
        })
        .await
        .expect("expected call message arrives")
    }

    pub(super) async fn send_chat(&self, text: &str) {
        let mut message = self
            .handle
            .build_chat(&self.contact, text.to_string(), vec![]);
        self.handle.send_chat(&mut message).await.unwrap();
    }

    pub(super) async fn finish(mut self) {
        self.handle.end_call().await;
        timeout(Duration::from_secs(10), async {
            while !matches!(
                read_message(&mut self.recv).await,
                Ok(ProtocolMessage::Goodbye { .. }) | Err(_)
            ) {}
        })
        .await
        .expect("the local core says goodbye");
        self.close().await;
    }

    pub(super) async fn close(self) {
        self.outbound.close(VarInt::from_u32(0), b"call finished");
        let _ = timeout(Duration::from_secs(10), self.session).await;
        self.client.close().await;
        self.server.close().await;
    }
}

/// A direct call offer from the scripted peer.
pub(super) fn hello(offer_id: u64) -> ProtocolMessage {
    ProtocolMessage::Hello {
        ringtone: None,
        audio_header: AudioHeader {
            sample_rate: 48_000,
            codec_enabled: false,
            vbr: false,
            residual_bits: 5.0,
        },
        room_hash: None,
        offer_id,
    }
}

/// Sends a message as the scripted peer.
pub(super) async fn write_message(
    send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
    message: &ProtocolMessage,
) -> std::io::Result<()> {
    send.send(Bytes::from(message.write_to_vec().unwrap()))
        .await
}

pub(super) fn video_control(message: ProtocolMessage) -> Option<VideoControl> {
    match message {
        ProtocolMessage::Video { envelope } => Some(envelope.open().unwrap()),
        _ => None,
    }
}
