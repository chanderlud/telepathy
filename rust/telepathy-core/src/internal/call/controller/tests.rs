use super::*;
use crate::internal::TelepathyHandle;
use crate::internal::directory::DirectoryHandle;
use crate::internal::messages::AudioHeader;
use crate::internal::video::call::tests::{display, from_newer_peer, iroh_pair};
use crate::internal::video::{VideoControl, VideoMessage, VideoRejectReason, VideoSessionId};
use crate::native::NativeCallbacks;
use crate::overlay::Overlay;
use crate::types::{CodecConfig, Contact, NetworkConfig, ScreenshareConfig};
use bytes::Bytes;
use futures_util::SinkExt;
use iroh::endpoint::{Connection, RecvStream, SendStream, VarInt};
use std::sync::Arc;
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use tokio::sync::Notify;
use tokio::time::timeout;
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};
use tokio_util::sync::CancellationToken;

type TestHandle = TelepathyHandle<NativeCallbacks, MockAudioHost<MockAudioInput, MockAudioOutput>>;

/// A real direct call between a local core and a scripted remote peer.
struct DirectCall {
    handle: TestHandle,
    contact: Contact,
    client: iroh::Endpoint,
    server: iroh::Endpoint,
    outbound: Connection,
    send: FramedWrite<SendStream, LengthDelimitedCodec>,
    recv: FramedRead<RecvStream, LengthDelimitedCodec>,
    session: tokio::task::JoinHandle<Result<()>>,
}

impl DirectCall {
    /// Connects and holds the local Connected callback until `release` is notified.
    async fn connect(release: Option<Arc<Notify>>) -> Self {
        let (client, server, outbound, inbound) = iroh_pair().await;
        let contact = Contact::new("Søren Ødegård".into(), client.id().to_string()).unwrap();
        let lookup_contact = contact.clone();
        let connected = Arc::new(Notify::new());
        let callbacks = NativeCallbacks::new(
            |_, _, response, _| response.send(true).unwrap(),
            move |_| {
                let contact = lookup_contact.clone();
                Box::pin(async move { Some(contact) })
            },
            {
                let connected = connected.clone();
                move |state| {
                    let connected = connected.clone();
                    let release = release.clone();
                    Box::pin(async move {
                        if matches!(state, CallState::Connected) {
                            connected.notify_one();
                            if let Some(release) = release {
                                release.notified().await;
                            }
                        }
                    })
                }
            },
            |_| Box::pin(async {}),
            |_| Box::pin(async { Vec::new() }),
            |_| Box::pin(async {}),
            |_| Box::pin(async {}),
            |_| Box::pin(async {}),
            |_| Box::pin(async {}),
        );
        let handle = TelepathyHandle::new(
            MockAudioHost::new(MockAudioInput::default(), 48_000, MockAudioOutput, 48_000),
            &NetworkConfig::default(),
            &ScreenshareConfig::default(),
            &Overlay::default(),
            &CodecConfig::new(false, false, 5.0),
            callbacks,
        );
        handle
            .set_identity(&server.secret_key().to_bytes())
            .await
            .unwrap();
        let core = handle.inner.clone();
        let (directory, task) = DirectoryHandle::new(
            core.core_state.call_slot.clone(),
            Arc::clone(&core.core_state.audio),
        );
        tokio::spawn(task.run());
        core.directories.install(&directory);
        let peer = client.id();
        let session = tokio::spawn(async move {
            core.initialize_session(
                peer,
                inbound,
                None,
                None,
                None,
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
        write_message(
            &mut send,
            &ProtocolMessage::Hello {
                ringtone: None,
                audio_header: AudioHeader {
                    sample_rate: 48_000,
                    codec_enabled: false,
                    vbr: false,
                    residual_bits: 5.0,
                },
                room_hash: None,
                offer_id: 0x9b2e_41d7_c03a_6f58,
            },
        )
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
        }
    }

    /// Reads call messages until one matches, failing if the call ends first.
    async fn expect<T>(&mut self, mut matches: impl FnMut(ProtocolMessage) -> Option<T>) -> T {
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

    async fn send_chat(&self, text: &str) {
        let mut message = self
            .handle
            .build_chat(&self.contact, text.to_string(), vec![]);
        self.handle.send_chat(&mut message).await.unwrap();
    }

    async fn finish(mut self) {
        self.handle.end_call().await;
        timeout(Duration::from_secs(10), async {
            while !matches!(
                read_message(&mut self.recv).await,
                Ok(ProtocolMessage::Goodbye { .. }) | Err(_)
            ) {}
        })
        .await
        .expect("the local core says goodbye");
        self.outbound.close(VarInt::from_u32(0), b"call finished");
        let _ = timeout(Duration::from_secs(10), self.session).await;
        self.client.close().await;
        self.server.close().await;
    }
}

fn video_control(message: ProtocolMessage) -> Option<VideoControl> {
    match message {
        ProtocolMessage::Video { envelope } => Some(envelope.open().unwrap()),
        _ => None,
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
    let capacity = call
        .handle
        .inner
        .session(&call.client.id())
        .await
        .expect("the direct call has a session")
        .message_sender
        .max_capacity();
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
