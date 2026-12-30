use crate::engine::call::slot::CallId;
use crate::engine::directory::DirectoryHandle;
use crate::engine::frontend_events::{EventAnswer, EventHandler};
use crate::engine::session::messages::{AudioHeader, ProtocolMessage};
use crate::engine::session::{ControlReader, ControlWriter};
use crate::engine::tests::iroh_pair;
use crate::engine::video::call::tests::display;
use crate::engine::video::{VideoControl, VideoMessage, VideoRejectReason};
use crate::engine::{ALPN, TelepathyHandle};
use crate::overlay::Overlay;
use crate::types::{
    CodecConfig, Contact, CoreEvent, NetworkConfig, ScreenshareConfig, VideoLifecycleEvent,
    VideoPhase, VideoSessionId,
};
use iroh::endpoint::Connection;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use tokio::sync::Semaphore;
use tokio::sync::mpsc::unbounded_channel;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

/// A caller that moves its accepted call from one session to the next, over the wire.
pub(super) struct MovingCaller {
    endpoints: [iroh::Endpoint; 2],
    handle: TelepathyHandle<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    directory: DirectoryHandle,
    /// The callee answers no video event until this gets permits.
    pub(super) awake: Arc<Semaphore>,
    pub(super) told: Arc<Mutex<Vec<VideoLifecycleEvent>>>,
    replaced: Vec<(Connection, ControlWriter, ControlReader)>,
}

impl MovingCaller {
    pub(super) async fn new() -> Self {
        let (client, server) = loop {
            let (client, server, ..) = iroh_pair().await;
            // A new connection of the peer that sorts first replaces its session.
            if client.id() < server.id() {
                break (client, server);
            }
        };
        let awake = Arc::new(Semaphore::new(0));
        let told = Arc::new(Mutex::new(Vec::new()));
        let (prompts, mut opened) = unbounded_channel();
        let on_event: EventHandler = {
            let (awake, told) = (Arc::clone(&awake), Arc::clone(&told));
            Arc::new(move |event| match event {
                CoreEvent::IncomingCall(call) => {
                    prompts.send(CallId(call.prompt_id)).unwrap();
                    Box::pin(async { Ok(()) })
                }
                CoreEvent::Video(event) => {
                    told.lock().unwrap().push(event);
                    let awake = Arc::clone(&awake);
                    Box::pin(async move {
                        awake.acquire().await?.forget();
                        Ok(())
                    })
                }
                _ => Box::pin(async { Ok(()) }) as EventAnswer,
            })
        };
        let handle = TelepathyHandle::new(
            MockAudioHost::default(),
            &NetworkConfig::default(),
            &ScreenshareConfig::default(),
            &Overlay::default(),
            &CodecConfig::default(),
            on_event,
        );
        let contact = Contact::new("Søren Ødegård".into(), client.id().to_string()).unwrap();
        handle
            .set_identity(&server.secret_key().to_bytes(), vec![contact], vec![])
            .await
            .unwrap();
        let slot = handle.call_slot.clone();
        tokio::spawn(async move {
            while let Some(call) = opened.recv().await {
                slot.answer(call, true);
            }
        });
        let (directory, task) =
            DirectoryHandle::new(handle.call_slot.clone(), Arc::clone(&handle.audio));
        tokio::spawn(task.run());
        handle.directories.install(&directory, server.id());
        Self {
            endpoints: [client, server],
            handle,
            directory,
            awake,
            told,
            replaced: Vec::new(),
        }
    }

    /// Opens a session that replaces the one before and sends the offer of the call on it.
    /// Returns whether the callee is in the call there.
    pub(super) async fn move_call(&mut self) -> bool {
        let [client, server] = &self.endpoints;
        let (connection, inbound) = tokio::join!(
            async { client.connect(server.addr(), ALPN).await.unwrap() },
            async { server.accept().await.unwrap().await.unwrap() },
        );
        let (sessions, directory) = (self.handle.sessions.clone(), self.directory.clone());
        let peer = client.id();
        tokio::spawn(async move {
            let scope = CancellationToken::new();
            sessions
                .initialize_session(peer, inbound, None, None, None, &scope, &scope, &directory)
                .await
        });
        let (send, recv) = connection.open_bi().await.unwrap();
        let writer = ControlWriter::new(connection.clone(), send);
        self.replaced
            .push((connection, writer, ControlReader::new(recv)));
        self.send(ProtocolMessage::Hello {
            ringtone: None,
            audio_header: AudioHeader {
                sample_rate: 48_000,
                codec_enabled: true,
                vbr: true,
                residual_bits: 5.0,
            },
            room_hash: None,
            offer_id: 0x5ea5_0000_0000_0001,
        });
        self.receives(|message| match message {
            ProtocolMessage::HelloAck { .. } => Some(true),
            ProtocolMessage::Reject { .. } | ProtocolMessage::Busy { .. } => Some(false),
            _ => None,
        })
        .await
    }

    pub(super) fn send(&mut self, message: ProtocolMessage) {
        let (_, writer, _) = self.replaced.last_mut().unwrap();
        writer.enqueue(&message).unwrap();
    }

    async fn receives<T>(&mut self, mut matches: impl FnMut(ProtocolMessage) -> Option<T>) -> T {
        let (_, _, reader) = self.replaced.last_mut().unwrap();
        timeout(Duration::from_secs(10), async {
            loop {
                if let Some(found) = matches(reader.next().await.expect("the session stays open")) {
                    return found;
                }
            }
        })
        .await
        .expect("the callee answers")
    }

    /// Waits until the frontend was told that `share` started and then ended.
    pub(super) async fn hears_the_end_of(&self, share: VideoSessionId) {
        let phases = || {
            let told = self.told.lock().unwrap();
            let events = told
                .iter()
                .filter(|event| event.identity.session_id == share);
            events.map(|event| event.phase).collect::<Vec<_>>()
        };
        timeout(Duration::from_secs(10), async {
            while phases().last() != Some(&VideoPhase::Terminal) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the frontend hears the end of every share");
        assert_eq!(phases(), [VideoPhase::Starting, VideoPhase::Terminal]);
    }

    /// Returns the ID of the offered share if the callee took it.
    pub(super) async fn offer(&mut self) -> Option<VideoSessionId> {
        let session_id = VideoSessionId::new();
        self.send(ProtocolMessage::video(VideoControl::offer(
            session_id,
            display(1280, 720),
        )));
        let taken = self
            .receives(|message| {
                let ProtocolMessage::Video { envelope } = message else {
                    return None;
                };
                let control = envelope.open().unwrap();
                (control.session_id() == session_id).then(|| match control.message() {
                    VideoMessage::Ready => true,
                    VideoMessage::Reject(VideoRejectReason::SessionUnavailable) => false,
                    other => panic!("the callee answers {other:?}"),
                })
            })
            .await;
        taken.then_some(session_id)
    }
}
