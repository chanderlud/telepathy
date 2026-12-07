use super::super::*;
use super::*;
use crate::internal::video::platform::{Decoder, Device, Encoder};
use crate::internal::video::{VIDEO_PROTOCOL_REVISION, VideoCodec};
use crate::types::{VideoLifecycleEvent, VideoPhase};
use speedy::{Readable, Writable};
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, channel};
use tokio::time::timeout;
use tokio_util::codec::FramedRead;

fn display(width: u32, height: u32) -> VideoMediaDescriptor {
    VideoMediaDescriptor::display(VideoCodec::H264, width, height)
}

fn recording() -> RecordingConfig {
    RecordingConfig {
        encoder: Encoder::Libx264,
        device: Device::GdiGrab,
        bitrate: 2_500_000,
        framerate: 30,
        height: Some(720),
    }
}

/// Encodes a call message the way a newer peer would: its video body revision is unknown here.
fn from_newer_peer(control: VideoControl) -> Vec<u8> {
    let mut bytes = ProtocolMessage::video(control).write_to_vec().unwrap();
    // The message tag and session id precede the envelope's revision byte.
    bytes[20] = VIDEO_PROTOCOL_REVISION + 1;
    bytes
}

fn newer_envelope(control: VideoControl) -> VideoEnvelope {
    let ProtocolMessage::Video { envelope } =
        ProtocolMessage::read_from_buffer(&from_newer_peer(control)).unwrap()
    else {
        unreachable!()
    };
    envelope
}

async fn iroh_pair() -> (iroh::Endpoint, iroh::Endpoint, Connection, Connection) {
    let server = iroh::Endpoint::builder(iroh::endpoint::presets::N0)
        .relay_mode(iroh::RelayMode::Disabled)
        .alpns(vec![crate::internal::ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let client = iroh::Endpoint::builder(iroh::endpoint::presets::N0)
        .relay_mode(iroh::RelayMode::Disabled)
        .bind()
        .await
        .unwrap();
    let (connection, inbound) = tokio::join!(
        client.connect(server.addr(), crate::internal::ALPN),
        async { server.accept().await.unwrap().await }
    );
    (client, server, connection.unwrap(), inbound.unwrap())
}

/// The local side of a direct call: session state, coordinator inputs, and the control wire.
struct Coordinator {
    client: iroh::Endpoint,
    server: iroh::Endpoint,
    remote: Connection,
    local: Connection,
    peer: PublicKey,
    state: SessionState,
    config: ScreenshareConfig,
    lifecycle: UnboundedReceiver<VideoLifecycleEvent>,
    control: FramedWrite<SendStream, LengthDelimitedCodec>,
    peer_reads: Option<FramedRead<RecvStream, LengthDelimitedCodec>>,
}

impl Coordinator {
    async fn connect() -> Self {
        let (client, server, remote, local) = iroh_pair().await;
        let peer = client.id();
        let (messages, _chat) = channel(8);
        let (events, lifecycle) = unbounded_channel();
        let state = SessionState::new(&messages, VideoSessions::new(peer.to_string(), events));
        let control =
            FramedWrite::new(local.open_uni().await.unwrap(), LengthDelimitedCodec::new());
        Self {
            client,
            server,
            remote,
            local,
            peer,
            state,
            config: ScreenshareConfig::default(),
            lifecycle,
            control,
            peer_reads: None,
        }
    }

    fn owner(&self) -> CallSlotSnapshot {
        CallSlotSnapshot {
            state: CallSlotState::ActiveDirect,
            direct_peer: Some(self.peer),
            generation: 1,
        }
    }

    /// Reads the next control the coordinator wrote to the peer.
    async fn peer_receives(
        remote: &Connection,
        reads: &mut Option<FramedRead<RecvStream, LengthDelimitedCodec>>,
    ) -> VideoControl {
        if reads.is_none() {
            let stream = timeout(Duration::from_secs(5), remote.accept_uni())
                .await
                .unwrap()
                .unwrap();
            *reads = Some(FramedRead::new(stream, LengthDelimitedCodec::new()));
        }
        let message = timeout(
            Duration::from_secs(5),
            read_message(reads.as_mut().unwrap()),
        )
        .await
        .expect("the coordinator writes a control")
        .unwrap();
        let ProtocolMessage::Video { envelope } = message else {
            panic!("expected a video control, got {message:?}");
        };
        envelope.open().unwrap()
    }

    async fn close(self) {
        self.local.close(0u32.into(), b"finished");
        self.client.close().await;
        self.server.close().await;
    }
}

async fn start(
    video: &mut CallVideo<'_>,
    peer: PublicKey,
    send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
) -> VideoSessionId {
    let (result, outcome) = oneshot::channel();
    video
        .handle_command(
            peer,
            send,
            VideoCommand::Start {
                config: recording(),
                descriptor: display(1920, 1080),
                result,
            },
        )
        .await
        .unwrap();
    let VideoStartOutcome::Requested(identity) = outcome.await.unwrap() else {
        panic!("an idle display starts");
    };
    identity.session_id
}

/// Admits a remote offer as if playback had been prepared, returning the reply.
async fn admit(
    video: &mut CallVideo<'_>,
    session_id: VideoSessionId,
    deadline: Instant,
) -> VideoControl {
    video
        .finish_admission(
            session_id,
            display(1280, 720),
            deadline,
            Ok(PlaybackConfig::new(Decoder::H264, 1280, 720)),
        )
        .await
}

async fn terminal(
    lifecycle: &mut UnboundedReceiver<VideoLifecycleEvent>,
    session_id: VideoSessionId,
) -> VideoLifecycleEvent {
    timeout(Duration::from_secs(5), async {
        loop {
            let event = lifecycle.recv().await.unwrap();
            if event.identity.session_id == session_id && event.phase == VideoPhase::Terminal {
                return event;
            }
        }
    })
    .await
    .expect("the session ends")
}

#[tokio::test(flavor = "multi_thread")]
async fn peer_can_share_its_display_while_receiving_one() {
    let mut call = Coordinator::connect().await;
    let owner = call.owner();
    let mut video = CallVideo::new(&call.state, &call.config, &call.local, owner).await;
    let local = start(&mut video, call.peer, &mut call.control).await;
    assert_eq!(
        Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await,
        VideoControl::offer(local, display(1920, 1080))
    );

    let remote = VideoSessionId::new();
    let offer = VideoEnvelope::seal(VideoControl::offer(remote, display(1280, 720)));
    assert_eq!(
        video.receive(&offer).await,
        None,
        "playback preparation begins"
    );
    let deadline = video
        .admission
        .take()
        .expect("the remote offer is being prepared")
        .deadline;
    assert_eq!(
        admit(&mut video, remote, deadline).await,
        VideoControl::ready(remote)
    );

    let phases: Vec<_> = std::iter::from_fn(|| call.lifecycle.try_recv().ok())
        .map(|event| (event.role, event.phase))
        .collect();
    assert_eq!(
        phases,
        [
            (crate::types::VideoRole::Sender, VideoPhase::Offering),
            (crate::types::VideoRole::Receiver, VideoPhase::Starting)
        ]
    );
    drop(video);
    call.state.teardown().await;
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unanswered_offer_expires_and_tells_the_peer() {
    let mut call = Coordinator::connect().await;
    let owner = call.owner();
    let mut video = CallVideo::new(&call.state, &call.config, &call.local, owner).await;
    let session_id = start(&mut video, call.peer, &mut call.control).await;
    Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await;
    video.offers.get_mut(&session_id).unwrap().deadline = Instant::now();

    let action = timeout(Duration::from_secs(2), video.next_action())
        .await
        .unwrap();
    assert!(matches!(action, VideoAction::Expire(expired) if expired == session_id));
    video
        .apply(action, call.peer, &mut call.control)
        .await
        .unwrap();

    assert_eq!(
        Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await,
        VideoControl::stop(session_id, VideoTerminalReason::Failed)
    );
    let ended = terminal(&mut call.lifecycle, session_id).await;
    assert_eq!(ended.terminal_reason, Some(VideoTerminalReason::Failed));
    drop(video);
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn worker_that_ends_on_its_own_tells_the_peer() {
    use crate::internal::video::transport::write_preamble;
    let mut call = Coordinator::connect().await;
    let owner = call.owner();
    let mut video = CallVideo::new(&call.state, &call.config, &call.local, owner).await;
    let session_id = VideoSessionId::new();
    let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
    assert_eq!(
        admit(&mut video, session_id, deadline).await,
        VideoControl::ready(session_id)
    );

    // The peer opens the session's stream but describes different media, so the receiver fails
    // without any local stop request.
    let mut stream = call.remote.open_uni().await.unwrap();
    let hevc = VideoMediaDescriptor::display(VideoCodec::Hevc, 1280, 720);
    write_preamble(&mut stream, VideoPreamble::new(session_id, hevc))
        .await
        .unwrap();
    let ended = timeout(Duration::from_secs(5), async {
        loop {
            match video.next_action().await {
                VideoAction::Ended(ended, reason) => return (ended, reason),
                action => video
                    .apply(action, call.peer, &mut call.control)
                    .await
                    .unwrap(),
            }
        }
    })
    .await
    .expect("the receiver ends on its own");
    assert_eq!(ended, (session_id, VideoTerminalReason::Failed));
    video
        .apply(
            VideoAction::Ended(ended.0, ended.1),
            call.peer,
            &mut call.control,
        )
        .await
        .unwrap();

    assert_eq!(
        Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await,
        VideoControl::stop(session_id, VideoTerminalReason::Failed)
    );
    assert_eq!(
        terminal(&mut call.lifecycle, session_id)
            .await
            .terminal_reason,
        Some(VideoTerminalReason::Failed)
    );
    drop(video);
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn call_end_reports_teardown_for_a_receiver_still_waiting_for_media() {
    let mut call = Coordinator::connect().await;
    let owner = call.owner();
    let mut video = CallVideo::new(&call.state, &call.config, &call.local, owner).await;
    let session_id = VideoSessionId::new();
    let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
    assert_eq!(
        admit(&mut video, session_id, deadline).await,
        VideoControl::ready(session_id)
    );

    // The call controller exits first, dropping the stream router, then tears down video.
    drop(video);
    assert!(
        timeout(
            Duration::from_millis(200),
            terminal(&mut call.lifecycle, session_id)
        )
        .await
        .is_err(),
        "a closed router alone must not end the receiver as a failure"
    );
    call.state
        .video
        .stop_all(VideoTerminalReason::Teardown)
        .await;

    assert_eq!(
        terminal(&mut call.lifecycle, session_id)
            .await
            .terminal_reason,
        Some(VideoTerminalReason::Teardown)
    );
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unreadable_controls_only_affect_their_own_session() {
    let mut call = Coordinator::connect().await;
    let owner = call.owner();
    let mut video = CallVideo::new(&call.state, &call.config, &call.local, owner).await;
    let live = VideoSessionId::new();
    let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
    assert_eq!(
        admit(&mut video, live, deadline).await,
        VideoControl::ready(live)
    );

    assert_eq!(
        video
            .receive(&newer_envelope(VideoControl::ready(live)))
            .await,
        Some(VideoControl::stop(live, VideoTerminalReason::Failed)),
        "a live session the peer can no longer describe ends"
    );
    assert_eq!(
        terminal(&mut call.lifecycle, live).await.terminal_reason,
        Some(VideoTerminalReason::Failed)
    );
    let unknown = VideoSessionId::new();
    assert_eq!(
        video
            .receive(&newer_envelope(VideoControl::ready(unknown)))
            .await,
        None,
        "unreadable replies to unknown sessions are ignored, so peers never loop"
    );
    assert_eq!(
        video
            .receive(&newer_envelope(VideoControl::offer(
                unknown,
                display(1280, 720)
            )))
            .await,
        Some(VideoControl::reject(
            unknown,
            VideoRejectReason::UnsupportedRevision
        ))
    );
    drop(video);
    call.close().await;
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[tokio::test(flavor = "multi_thread")]
async fn routed_stream_without_media_obeys_the_session_deadline_or_a_remote_stop() {
    use crate::internal::video::transport::write_preamble;
    let mut call = Coordinator::connect().await;
    let owner = call.owner();
    let mut video = CallVideo::new(&call.state, &call.config, &call.local, owner).await;

    for reason in [VideoTerminalReason::Failed, VideoTerminalReason::Stopped] {
        let session_id = VideoSessionId::new();
        let deadline = Instant::now() + Duration::from_secs(1);
        assert_eq!(
            admit(&mut video, session_id, deadline).await,
            VideoControl::ready(session_id)
        );
        let mut stream = call.remote.open_uni().await.unwrap();
        write_preamble(
            &mut stream,
            VideoPreamble::new(session_id, display(1280, 720)),
        )
        .await
        .unwrap();
        if reason == VideoTerminalReason::Stopped {
            let stop = VideoEnvelope::seal(VideoControl::stop(session_id, reason));
            assert_eq!(video.receive(&stop).await, None);
        }
        // Keep the stream open without media until the receiver gives up or is stopped.
        // The bound only catches hangs; the 1s session deadline is what ends startup.
        let ended = timeout(Duration::from_secs(10), async {
            loop {
                select! {
                    action = video.next_action() => {
                        video.apply(action, call.peer, &mut call.control).await.unwrap();
                    }
                    Some(event) = call.lifecycle.recv() => {
                        if event.identity.session_id == session_id && event.phase == VideoPhase::Terminal {
                            return event;
                        }
                    }
                }
            }
        })
        .await
        .expect("startup ends within the session budget");
        assert_eq!(ended.terminal_reason, Some(reason));
        drop(stream);
    }
    drop(video);
    call.close().await;
}

#[cfg(feature = "native")]
mod direct_call {
    use super::*;
    use crate::internal::TelepathyHandle;
    use crate::internal::messages::AudioHeader;
    use crate::native::NativeCallbacks;
    use crate::overlay::Overlay;
    use crate::types::{CallState, CodecConfig, Contact, NetworkConfig};
    use bytes::Bytes;
    use futures_util::SinkExt;
    use iroh::endpoint::VarInt;
    use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
    use tokio::sync::Notify;

    type TestHandle =
        TelepathyHandle<NativeCallbacks, MockAudioHost<MockAudioInput, MockAudioOutput>>;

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
            let peer = client.id();
            let session = tokio::spawn(async move {
                core.initialize_session(peer, inbound, None, None, None, &CancellationToken::new())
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
        let capacity = call.handle.inner.session_states.read().await[&call.client.id()]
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

    #[tokio::test]
    async fn video_start_requires_a_live_controller_for_the_active_generation() {
        use iroh::SecretKey;
        use telepathy_audio::devices::CpalAudioHost;

        let core = TelepathyCore::new(
            CpalAudioHost::new(),
            &NetworkConfig::default(),
            &ScreenshareConfig::default(),
            &Overlay::default(),
            &CodecConfig::default(),
            NativeCallbacks::new(
                |_, _, _, _| {},
                |_| Box::pin(async { None }),
                |_| Box::pin(async {}),
                |_| Box::pin(async {}),
                |_| Box::pin(async { Vec::new() }),
                |_| Box::pin(async {}),
                |_| Box::pin(async {}),
                |_| Box::pin(async {}),
                |_| Box::pin(async {}),
            ),
        );
        let peer = SecretKey::generate().public();
        let (messages, _receiver) = channel(8);
        let state = Arc::new(SessionState::new(&messages, core.session_video(peer)));
        core.session_states
            .write()
            .await
            .insert(peer, Arc::clone(&state));
        assert!(
            core.core_state
                .call_slot
                .try_acquire(CallSlotState::ActiveDirect, Some(peer))
                .unwrap()
        );

        // The audio controller has exited, but call teardown still owns the call slot.
        assert_eq!(
            core.request_video_source(peer, VideoSource::Display).await,
            VideoStartOutcome::NoSession
        );

        // Poll an actual start until preparation yields, then hang up and redial the same peer.
        let slot = &core.core_state.call_slot;
        let first = slot.snapshot().unwrap();
        let first_controller = state.open_video_commands(first).await;
        let commands = core.direct_video_commands(peer).await.unwrap();
        let (_prepared, preparing) = oneshot::channel();
        let starting = prepare_video_start(commands, async { preparing.await.unwrap() });
        tokio::pin!(starting);
        assert!(futures_util::poll!(&mut starting).is_pending());
        drop(first_controller);
        assert!(slot.release_if_match(first).unwrap());
        assert!(
            slot.try_acquire(CallSlotState::ActiveDirect, Some(peer))
                .unwrap()
        );
        let mut replacement = state.open_video_commands(slot.snapshot().unwrap()).await;
        assert_eq!(starting.await, VideoStartOutcome::NoSession);
        assert!(matches!(
            replacement.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
    }
}

#[tokio::test]
async fn aborted_preparation_drops_the_probe_without_submitting_a_start() {
    let (prepared, preparing) = oneshot::channel();
    let (commands, mut receiver) = tokio::sync::mpsc::channel(1);
    let mut starting = Box::pin(prepare_video_start(commands.clone(), async {
        preparing.await.unwrap()
    }));
    assert!(futures_util::poll!(&mut starting).is_pending());
    drop(starting);
    assert!(prepared.is_closed());
    assert!(matches!(
        receiver.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
}
