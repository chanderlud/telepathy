use super::*;
use crate::internal::TelepathyHandle;
use crate::internal::call::port::CALL_CHAT_CAPACITY;
use crate::internal::call::slot::CallSlotState;
use crate::internal::callbacks::{EventAnswer, EventHandler};
use crate::internal::directory::DirectoryHandle;
use crate::internal::error::ErrorKind;
use crate::internal::messages::AudioHeader;
use crate::internal::session::read_message;
use crate::internal::video::VideoMediaDescriptor;
use crate::internal::video::call::prepare_video_start;
use crate::internal::video::call::tests::{display, from_newer_peer, iroh_pair};
use crate::internal::video::{VideoControl, VideoMessage, VideoRejectReason, VideoSessionId};
use crate::overlay::Overlay;
use crate::types::{CallState, CoreEvent};
use crate::types::{
    CodecConfig, Contact, NetworkConfig, RecordingConfig, ScreenshareConfig, VideoStartOutcome,
    VideoUnavailable,
};
use bytes::Bytes;
use futures_util::SinkExt;
use iroh::endpoint::{Connection, RecvStream, SendStream, VarInt};
use speedy::Writable;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::sync::{Notify, oneshot};
use tokio::time::timeout;
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};
use tokio_util::sync::CancellationToken;

type TestHandle = TelepathyHandle<MockAudioHost<MockAudioInput, MockAudioOutput>>;

/// The offer the scripted peer's call is accepted for.
const ACCEPTED_OFFER: u64 = 0x9b2e_41d7_c03a_6f58;

/// A direct call offer from the scripted peer.
fn hello(offer_id: u64) -> ProtocolMessage {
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
async fn write_message(
    send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
    message: &ProtocolMessage,
) -> std::io::Result<()> {
    send.send(Bytes::from(message.write_to_vec().unwrap()))
        .await
}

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
    /// The text of every chat message the frontend was given.
    chats: UnboundedReceiver<String>,
}

impl DirectCall {
    /// Connects and holds the local Connected callback until `release` is notified.
    async fn connect(release: Option<Arc<Notify>>) -> Self {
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
            .set_identity(&server.secret_key().to_bytes(), vec![contact.clone()])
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
        self.close().await;
    }

    async fn close(self) {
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

/// A caller that hangs up while the callee's `HelloAck` is in flight withdraws
/// the offer the callee already answered. The callee's call ends quietly, and a
/// withdrawal of any other offer leaves it running.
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

/// A peer that hangs up right after its last message sends both at once. On one
/// thread the controller reads both, and ends the call, before the frontend is
/// given the message.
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

/// Hanging up closes the call's port before the slot is released: a video
/// start still preparing its source and any later chat see an ended call.
#[tokio::test(flavor = "multi_thread")]
async fn hang_up_answers_a_blocked_video_start_and_closes_chat() {
    let call = DirectCall::connect(None).await;
    let port = call
        .handle
        .call_ports
        .open_port(call.client.id())
        .await
        .expect("the live call has a port");
    let (_prepared, preparing) = oneshot::channel::<
        std::result::Result<(RecordingConfig, VideoMediaDescriptor), VideoUnavailable>,
    >();
    let starting = tokio::spawn(prepare_video_start(port.video(), async move {
        preparing.await.expect("preparation stays pending")
    }));

    call.handle.end_call().await;

    assert!(
        !port.is_open(),
        "the port closes before the call releases its slot"
    );
    assert_eq!(
        call.handle.call_slot.current(),
        CallSlotState::Idle,
        "end_call returns once the call released its slot"
    );
    assert_eq!(
        timeout(Duration::from_secs(5), starting)
            .await
            .expect("the blocked start is answered")
            .unwrap(),
        VideoStartOutcome::NoSession
    );
    let mut late = call.handle.build_chat(
        &call.contact,
        "Bist du noch da? 📞".to_string(),
        vec![("noten.pdf".to_string(), vec![0x25, 0x50, 0x44, 0x46])],
    );
    let refused = call.handle.send_chat(&mut late).await;
    assert!(matches!(
        refused.map_err(|error| error.kind),
        Err(ErrorKind::NoActiveCall)
    ));
    assert_eq!(
        late.attachments[0].data,
        vec![0x25, 0x50, 0x44, 0x46],
        "a refused message keeps its attachment bytes"
    );
    call.finish().await;
}

/// Who stops the running share before the call is probed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum StoppedBy {
    Nobody,
    LocalUser,
    Peer,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Probe {
    Chat,
    HangUp,
}

/// A gated worker stands in for an FFmpeg process that is slow
/// to exit. It finishes only once the test releases it. Returns whether the
/// probe reached the peer before the release. A local stop must answer only after it.
async fn probe_reaches_peer_while_worker_finishes(stopped_by: StoppedBy, probe: Probe) -> bool {
    let mut call = DirectCall::connect(None).await;
    let peer = call.client.id();
    let state = call.handle.directories.session(&peer).await.unwrap();
    let session_id = VideoSessionId::new();
    let launch = state
        .video
        .admit(session_id, display(1280, 720))
        .await
        .unwrap();
    let (cancelled, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let worker = {
        let (stop, cancelled, release) = (
            launch.cancellation().clone(),
            cancelled.clone(),
            release.clone(),
        );
        async move {
            stop.cancelled().await;
            cancelled.notify_one();
            release.notified().await;
            crate::types::VideoTerminalReason::Stopped
        }
    };
    assert!(state.video.install(&launch, worker).await);
    let identity = crate::types::VideoSessionIdentity {
        peer_id: peer.to_string(),
        session_id,
    };
    let DirectCall {
        handle,
        contact,
        send,
        recv,
        ..
    } = &mut call;
    if stopped_by == StoppedBy::Peer {
        let stop = VideoControl::stop(session_id, crate::types::VideoTerminalReason::Stopped);
        write_message(send, &ProtocolMessage::video(stop))
            .await
            .unwrap();
    }
    let released = AtomicBool::new(false);
    let stopping = async {
        if stopped_by == StoppedBy::LocalUser {
            handle.stop_video_source(identity).await;
            assert!(
                released.load(Relaxed),
                "the stop was answered while the share's process still ran"
            );
        }
    };
    let probing = async {
        if stopped_by != StoppedBy::Nobody {
            timeout(Duration::from_secs(10), cancelled.notified())
                .await
                .expect("the share is stopping");
        }
        let acting = async {
            match probe {
                Probe::Chat => {
                    let mut chat = handle.build_chat(contact, "Hörst du mich? 👋".into(), vec![]);
                    handle.send_chat(&mut chat).await.unwrap();
                }
                Probe::HangUp => handle.end_call().await,
            }
        };
        let observing = async {
            let observed = timeout(Duration::from_secs(10), async {
                loop {
                    match (
                        probe,
                        read_message(recv)
                            .await
                            .expect("the control stream is open"),
                    ) {
                        (Probe::Chat, ProtocolMessage::Chat { .. })
                        | (Probe::HangUp, ProtocolMessage::Goodbye { .. }) => break,
                        _ => {}
                    }
                }
            })
            .await;
            // In the failure case, let the blocked operation unwind before
            // checking whether the peer saw it in time.
            released.store(true, Relaxed);
            release.notify_one();
            observed.is_ok()
        };
        let ((), before_release) = tokio::join!(acting, observing);
        before_release
    };
    let ((), before_release) = tokio::join!(stopping, probing);
    if probe == Probe::Chat {
        call.finish().await;
    } else {
        call.close().await;
    }
    before_release
}

/// MEDIA-01: stopping a share must not hold up the rest of the call until the share's
/// process has exited.
#[tokio::test(flavor = "multi_thread")]
async fn media_01_a_stopping_share_holds_up_neither_chat_nor_a_hang_up() {
    for stopped_by in [StoppedBy::Nobody, StoppedBy::LocalUser, StoppedBy::Peer] {
        for probe in [Probe::Chat, Probe::HangUp] {
            assert!(
                probe_reaches_peer_while_worker_finishes(stopped_by, probe).await,
                "{probe:?} waited for the worker of a share stopped by {stopped_by:?}"
            );
        }
    }
}
