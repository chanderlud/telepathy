#[cfg(feature = "native")]
mod direct_call {
    use super::*;
    use crate::internal::call::slot::CallSlotState;
    use crate::internal::callbacks::{EventAnswer, EventHandler};
    use crate::internal::directory::Admission;
    use crate::overlay::Overlay;
    use crate::types::{CodecConfig, NetworkConfig};

    #[tokio::test]
    async fn video_start_requires_a_live_controller_for_the_active_generation() {
        use iroh::SecretKey;
        use telepathy_audio::devices::CpalAudioHost;

        let handle = crate::internal::TelepathyHandle::new(
            CpalAudioHost::new(),
            &NetworkConfig::default(),
            &ScreenshareConfig::default(),
            &Overlay::default(),
            &CodecConfig::default(),
            Arc::new(|_| Box::pin(async { Ok(()) }) as EventAnswer) as EventHandler,
        );
        let peer = SecretKey::generate().public();
        let state = Arc::new(SessionState::new(super::session_video(
            &handle.events,
            peer,
        )));
        let (directory, task) = crate::internal::directory::DirectoryHandle::new(
            handle.call_slot.clone(),
            Arc::clone(&handle.audio),
        );
        tokio::spawn(task.run());
        handle
            .directories
            .install(&directory, iroh::SecretKey::generate().public());
        assert!(matches!(
            directory
                .admit(peer, Arc::clone(&state), true, Default::default())
                .await,
            Admission::Published { predecessor: None }
        ));
        assert!(
            handle
                .call_slot
                .try_acquire(CallSlotState::ActiveDirect, Some(peer))
        );

        // The audio controller has exited, but call teardown still owns the call slot.
        assert_eq!(
            handle
                .call_ports
                .request_video_source(&handle.screenshare_config, peer, VideoSource::Display)
                .await,
            VideoStartOutcome::NoSession
        );

        // Poll an actual start until preparation yields, then hang up and redial the same peer.
        let slot = &handle.call_slot;
        let first = slot.snapshot().id();
        let first_call = state.open_call_port(first);
        let commands = handle.call_ports.direct_video_commands(peer).await.unwrap();
        let (_prepared, preparing) = oneshot::channel();
        let starting = prepare_video_start(commands, async { preparing.await.unwrap() });
        tokio::pin!(starting);
        assert!(futures_util::poll!(&mut starting).is_pending());
        drop(first_call);
        assert!(slot.end(first, None));
        assert!(slot.try_acquire(CallSlotState::ActiveDirect, Some(peer)));
        let mut replacement = state.open_call_port(slot.snapshot().id());
        assert_eq!(starting.await, VideoStartOutcome::NoSession);
        assert!(matches!(
            replacement.video.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
    }
}

#[cfg(target_os = "linux")]
mod shares;

use super::*;
use crate::internal::call::port::CALL_VIDEO_CAPACITY;
use crate::internal::session::SessionState;
use crate::internal::session::{control_codec, read_message};
use crate::internal::video::platform::{Decoder, Device, Encoder};
use crate::internal::video::{VIDEO_PROTOCOL_REVISION, VideoCodec};
use crate::types::{VideoLifecycleEvent, VideoMediaFormat, VideoPhase};
use speedy::{Readable, Writable};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::AtomicUsize;
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::sync::mpsc::{UnboundedReceiver, channel};
use tokio::time::timeout;
use tokio_util::codec::{FramedRead, LengthDelimitedCodec};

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
    control: ControlWriter,
    peer_reads: Option<FramedRead<RecvStream, LengthDelimitedCodec>>,
}

impl Coordinator {
    async fn connect() -> Self {
        let (client, server, remote, local) = iroh_pair().await;
        let peer = client.id();
        let (events, lifecycle) = unbounded_channel();
        let state = SessionState::new(VideoSessions::new(peer.to_string(), events));
        let control = ControlWriter::new(local.clone(), local.open_uni().await.unwrap());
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
            *reads = Some(FramedRead::new(stream, control_codec()));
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

pub(in crate::internal) fn display(width: u32, height: u32) -> VideoMediaDescriptor {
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
pub(in crate::internal) fn from_newer_peer(control: VideoControl) -> Vec<u8> {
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

pub(in crate::internal) async fn iroh_pair()
-> (iroh::Endpoint, iroh::Endpoint, Connection, Connection) {
    let loopback_endpoint = || {
        iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
            .relay_mode(iroh::RelayMode::Disabled)
            .clear_ip_transports()
            .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .unwrap()
    };
    let server = loopback_endpoint()
        .alpns(vec![crate::internal::ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let client = loopback_endpoint().bind().await.unwrap();
    let (connection, inbound) = tokio::join!(
        client.connect(server.addr(), crate::internal::ALPN),
        async { server.accept().await.unwrap().await }
    );
    (client, server, connection.unwrap(), inbound.unwrap())
}

/// A port with no senders. Tests drive a coordinator's commands directly.
fn idle_port() -> Receiver<VideoCommand> {
    channel(CALL_VIDEO_CAPACITY).1
}

async fn start(
    video: &mut CallVideo<'_>,
    peer: PublicKey,
    send: &mut ControlWriter,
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
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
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
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let session_id = start(&mut video, call.peer, &mut call.control).await;
    Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await;
    let unknown = VideoSessionId::new();
    let rejection = VideoEnvelope::seal(VideoControl::reject(
        unknown,
        VideoRejectReason::SessionUnavailable,
    ));
    assert_eq!(video.receive(&rejection).await, None);
    assert!(
        video
            .offers
            .as_ref()
            .is_some_and(|offer| offer.session_id == session_id),
        "an unknown session must not take the live pending offer"
    );
    video.offers.as_mut().unwrap().deadline = Instant::now();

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
    assert!(video.offers.is_none(), "an offer expires once");
    let ended = terminal(&mut call.lifecycle, session_id).await;
    assert_eq!(ended.terminal_reason, Some(VideoTerminalReason::Failed));
    drop(video);
    call.close().await;
}

/// An offer that is kept after its end would expire a second time.
#[tokio::test(flavor = "multi_thread")]
async fn every_end_of_a_local_offer_forgets_it() {
    type Answer = fn(VideoSessionId) -> VideoEnvelope;
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let answers: [(Answer, VideoTerminalReason); 3] = [
        (
            |session_id| {
                let unsupported = VideoRejectReason::UnsupportedCodec;
                VideoEnvelope::seal(VideoControl::reject(session_id, unsupported))
            },
            VideoTerminalReason::Rejected,
        ),
        (
            |session_id| {
                let stopped = VideoTerminalReason::Stopped;
                VideoEnvelope::seal(VideoControl::stop(session_id, stopped))
            },
            VideoTerminalReason::Stopped,
        ),
        (
            |session_id| newer_envelope(VideoControl::ready(session_id)),
            VideoTerminalReason::Failed,
        ),
    ];
    for (answer, reason) in answers {
        let session_id = start(&mut video, call.peer, &mut call.control).await;
        assert!(video.offers.is_some());

        video.receive(&answer(session_id)).await;

        assert!(video.offers.is_none(), "{reason:?}");
        let ended = terminal(&mut call.lifecycle, session_id).await;
        assert_eq!(ended.terminal_reason, Some(reason));
    }

    let session_id = start(&mut video, call.peer, &mut call.control).await;
    let (result, outcome) = oneshot::channel();
    let stop = VideoCommand::Stop { session_id, result };
    video
        .handle_command(call.peer, &mut call.control, stop)
        .await
        .unwrap();
    assert_eq!(outcome.await.unwrap(), VideoStopOutcome::Stopped);
    assert!(video.offers.is_none());
    drop(video);
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_same_offer_can_wait_for_the_preparation_in_progress() {
    let call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let session_id = VideoSessionId::new();
    let offer = |session_id, width, height| {
        VideoEnvelope::seal(VideoControl::offer(session_id, display(width, height)))
    };
    assert_eq!(video.receive(&offer(session_id, 1280, 720)).await, None);

    assert_eq!(video.receive(&offer(session_id, 1280, 720)).await, None);
    let refused = VideoRejectReason::SessionUnavailable;
    let other = VideoSessionId::new();
    assert_eq!(
        video.receive(&offer(other, 1280, 720)).await,
        Some(VideoControl::reject(other, refused))
    );
    assert_eq!(
        video.receive(&offer(session_id, 640, 360)).await,
        Some(VideoControl::reject(session_id, refused))
    );

    assert!(video.admission.is_some());
    drop(video);
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_offer_that_cannot_be_played_is_rejected_with_the_reason() {
    let call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let hevc = VideoMediaFormat::MpegTs(VideoCodec::Hevc);
    let playback = PlaybackConfig::new(Decoder::H264, 1280, 720);
    let later = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
    for (prepared, deadline, reason) in [
        (
            Err(VideoUnavailable::FormatUnavailable(hevc)),
            later,
            VideoRejectReason::UnsupportedCodec,
        ),
        (
            Err(VideoUnavailable::SourceUnavailable(VideoSource::Display)),
            later,
            VideoRejectReason::UnsupportedSource,
        ),
        (
            Err(VideoUnavailable::RuntimeUnavailable),
            later,
            VideoRejectReason::SessionUnavailable,
        ),
        // The peer has given up on an offer whose preparation took this long.
        (
            Ok(playback),
            Instant::now(),
            VideoRejectReason::SessionUnavailable,
        ),
    ] {
        let session_id = VideoSessionId::new();
        assert_eq!(
            video
                .finish_admission(session_id, display(1280, 720), deadline, prepared)
                .await,
            VideoControl::reject(session_id, reason)
        );
    }
    drop(video);
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_share_that_starts_on_a_closed_connection_ends_with_the_transport() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let session_id = start(&mut video, call.peer, &mut call.control).await;
    call.local.close(0u32.into(), b"network lost");

    let ready = VideoEnvelope::seal(VideoControl::ready(session_id));
    assert_eq!(video.receive(&ready).await, None);

    assert_eq!(
        terminal(&mut call.lifecycle, session_id)
            .await
            .terminal_reason,
        Some(VideoTerminalReason::TransportEnded)
    );
    drop(video);
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn worker_that_ends_on_its_own_tells_the_peer() {
    use crate::internal::video::transport::write_preamble;
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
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
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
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
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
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

/// The peer offered a share this side can read, then sent something about it that it cannot.
#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_control_ends_a_share_that_is_still_being_prepared() {
    let call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    for unreadable in [
        VideoControl::ready as fn(VideoSessionId) -> VideoControl,
        |session_id| VideoControl::offer(session_id, display(1280, 720)),
    ] {
        let preparing = VideoSessionId::new();
        let offer = VideoEnvelope::seal(VideoControl::offer(preparing, display(1280, 720)));
        assert_eq!(video.receive(&offer).await, None);
        let other = newer_envelope(VideoControl::ready(VideoSessionId::new()));
        assert_eq!(video.receive(&other).await, None);
        assert!(
            video.admission.is_some(),
            "another session's control leaves the preparation alone"
        );

        assert_eq!(
            video.receive(&newer_envelope(unreadable(preparing))).await,
            Some(VideoControl::stop(preparing, VideoTerminalReason::Failed))
        );
        assert!(
            video.admission.is_none(),
            "no player starts for a share that has ended"
        );
    }
    drop(video);
    call.close().await;
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[tokio::test(flavor = "multi_thread")]
async fn routed_stream_without_media_obeys_the_session_deadline_or_a_remote_stop() {
    use crate::internal::video::transport::write_preamble;
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());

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

#[tokio::test(flavor = "multi_thread")]
async fn call_end_abandons_playback_preparation_and_ends_unanswered_offers() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let offered = start(&mut video, call.peer, &mut call.control).await;
    let remote = VideoSessionId::new();
    let offer = VideoEnvelope::seal(VideoControl::offer(remote, display(1280, 720)));
    assert_eq!(
        video.receive(&offer).await,
        None,
        "playback preparation begins"
    );
    // Hold preparation open, as a platform still probing for a decoder would.
    let (held, abandoned) = oneshot::channel::<()>();
    video
        .admission
        .as_mut()
        .expect("the offer is preparing")
        .prepare = Box::pin(async move {
        let _held = held;
        std::future::pending().await
    });

    timeout(Duration::from_secs(5), video.shut_down())
        .await
        .expect("call end does not wait for playback preparation");

    assert!(
        abandoned.await.is_err(),
        "the preparation future was dropped"
    );
    assert_eq!(
        terminal(&mut call.lifecycle, offered).await.terminal_reason,
        Some(VideoTerminalReason::Teardown)
    );
    let later: Vec<_> = std::iter::from_fn(|| call.lifecycle.try_recv().ok()).collect();
    assert!(
        later.is_empty(),
        "the remote offer never became a session: {later:?}"
    );
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_video_commands_are_answered_when_the_call_closes() {
    let mut call = Coordinator::connect().await;
    let (commands, receiver) = channel(CALL_VIDEO_CAPACITY);
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, receiver);
    let (start_result, started) = oneshot::channel();
    commands
        .send(VideoCommand::Start {
            config: recording(),
            descriptor: display(1920, 1080),
            result: start_result,
        })
        .await
        .unwrap();
    let (stop_result, stopped) = oneshot::channel();
    commands
        .send(VideoCommand::Stop {
            session_id: VideoSessionId::new(),
            result: stop_result,
        })
        .await
        .unwrap();

    video.close_commands();

    // Bounded so a command left unanswered fails here instead of hanging.
    let answered = Duration::from_millis(500);
    assert_eq!(
        timeout(answered, started).await.unwrap().unwrap(),
        VideoStartOutcome::NoSession
    );
    assert_eq!(
        timeout(answered, stopped).await.unwrap().unwrap(),
        VideoStopOutcome::NotFound
    );
    assert!(commands.is_closed());
    let (late_result, _late) = oneshot::channel();
    assert!(
        commands
            .send(VideoCommand::Stop {
                session_id: VideoSessionId::new(),
                result: late_result,
            })
            .await
            .is_err(),
        "a closed call admits no further commands"
    );
    video.shut_down().await;
    assert!(
        call.lifecycle.try_recv().is_err(),
        "a settled start never offered a session"
    );
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_stop_during_call_end_reports_one_terminal_event() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let session_id = VideoSessionId::new();
    let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
    assert_eq!(
        admit(&mut video, session_id, deadline).await,
        VideoControl::ready(session_id)
    );

    // The receiver's worker is installed and waiting for media. The call ends
    // while the frontend stops the same session and the session is torn down.
    let sessions = Arc::clone(&call.state.video);
    timeout(Duration::from_secs(5), async {
        tokio::join!(
            video.shut_down(),
            sessions.stop(session_id, VideoTerminalReason::Stopped),
            call.state.teardown(),
        )
    })
    .await
    .expect("every stop waits for the same worker join");

    let terminals: Vec<_> = std::iter::from_fn(|| call.lifecycle.try_recv().ok())
        .filter(|event| {
            event.identity.session_id == session_id && event.phase == VideoPhase::Terminal
        })
        .collect();
    assert_eq!(terminals.len(), 1, "{terminals:?}");
    assert!(matches!(
        terminals[0].terminal_reason,
        Some(VideoTerminalReason::Teardown | VideoTerminalReason::Stopped)
    ));
    call.close().await;
}

/// A peer can offer and stop shares faster than the frontend takes their events.
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_that_keeps_offering_shares_fills_no_queue_behind_a_stalled_frontend() {
    let call = Coordinator::connect().await;
    let delivered = Arc::new(AtomicUsize::new(0));
    let answers = Arc::new(Semaphore::new(0));
    let frontend = FrontendEvents::new({
        let (delivered, answers) = (Arc::clone(&delivered), Arc::clone(&answers));
        Arc::new(move |_| {
            delivered.fetch_add(1, Relaxed);
            let answers = Arc::clone(&answers);
            Box::pin(async move {
                answers.acquire().await.unwrap().forget();
                Ok(())
            })
        })
    });
    let sessions = Arc::new(session_video(&frontend, call.peer));
    let mut video = CallVideo::new(&sessions, &call.config, &call.local, idle_port());
    let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
    let mut offer_and_stop = async || {
        let session_id = VideoSessionId::new();
        let answer = admit(&mut video, session_id, deadline).await;
        let stop = VideoControl::stop(session_id, VideoTerminalReason::Stopped);
        video.receive(&VideoEnvelope::seal(stop)).await;
        sessions.stop_all(VideoTerminalReason::Stopped).await;
        answer.message()
    };
    let refused = VideoMessage::Reject(VideoRejectReason::SessionUnavailable);

    assert_eq!(offer_and_stop().await, VideoMessage::Ready);
    for _ in 0..500 {
        offer_and_stop().await;
    }
    assert_eq!(offer_and_stop().await, refused);

    answers.add_permits(Semaphore::MAX_PERMITS);
    timeout(Duration::from_secs(5), async {
        while offer_and_stop().await == refused {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("shares are admitted again once the frontend has caught up");
    let delivered = delivered.load(Relaxed);
    assert!(delivered < 100, "{delivered} events were waiting");
    drop(offer_and_stop);
    drop(video);
    call.close().await;
}

#[tokio::test]
async fn a_share_of_an_impossible_size_is_refused_before_it_is_offered() {
    let (commands, mut offered) = channel(1);
    let prepared = async { Ok((recording(), display(0, 1080))) };

    let outcome = timeout(
        Duration::from_secs(5),
        prepare_video_start(commands, prepared),
    )
    .await
    .expect("nothing is asked of the call");

    let unavailable = VideoUnavailable::ConfigurationUnavailable;
    assert_eq!(outcome, VideoStartOutcome::Unavailable(unavailable));
    assert!(offered.try_recv().is_err());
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

/// The user gave the request up before the call took it up, so nothing is offered.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_nobody_waits_for_offers_nothing() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let (result, outcome) = oneshot::channel();
    drop(outcome);
    let abandoned = VideoCommand::Start {
        config: recording(),
        descriptor: display(1920, 1080),
        result,
    };
    video
        .handle_command(call.peer, &mut call.control, abandoned)
        .await
        .unwrap();
    assert!(call.lifecycle.try_recv().is_err(), "no session began");

    let session_id = start(&mut video, call.peer, &mut call.control).await;
    assert_eq!(
        Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await,
        VideoControl::offer(session_id, display(1920, 1080)),
        "the peer's first control is the offer of the share the user waits for"
    );
    drop(video);
    call.state.teardown().await;
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_share_of_the_display_is_refused_while_the_first_is_offered() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    start(&mut video, call.peer, &mut call.control).await;

    let (result, outcome) = oneshot::channel();
    let second = VideoCommand::Start {
        config: recording(),
        descriptor: display(1920, 1080),
        result,
    };
    video
        .handle_command(call.peer, &mut call.control, second)
        .await
        .unwrap();

    assert_eq!(outcome.await.unwrap(), VideoStartOutcome::AlreadyActive);
    let phases: Vec<_> = std::iter::from_fn(|| call.lifecycle.try_recv().ok())
        .map(|event| event.phase)
        .collect();
    assert_eq!(phases, [VideoPhase::Offering]);
    drop(video);
    call.state.teardown().await;
    call.close().await;
}

/// The control stream is gone when the offer is to be written. The user hears that the
/// share failed, and its session ends.
#[tokio::test(flavor = "multi_thread")]
async fn a_share_whose_offer_cannot_be_sent_fails_and_ends_its_session() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    call.local.close(0u32.into(), b"network lost");

    let (result, outcome) = oneshot::channel();
    let start = VideoCommand::Start {
        config: recording(),
        descriptor: display(1920, 1080),
        result,
    };
    let sent = video
        .handle_command(call.peer, &mut call.control, start)
        .await;

    assert!(
        sent.is_err(),
        "the call hears that its control stream failed"
    );
    assert_eq!(
        outcome.await.unwrap(),
        VideoStartOutcome::Failed(VideoTerminalReason::Failed)
    );
    let offering = call.lifecycle.recv().await.unwrap();
    assert_eq!(offering.phase, VideoPhase::Offering);
    assert_eq!(
        terminal(&mut call.lifecycle, offering.identity.session_id)
            .await
            .terminal_reason,
        Some(VideoTerminalReason::Failed)
    );
    drop(video);
    call.close().await;
}

/// The user gives the request up while its offer is being made. The peer may read the
/// offer, so it reads the end of the share as well.
#[tokio::test(flavor = "multi_thread")]
async fn a_share_given_up_while_it_is_offered_is_withdrawn() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let (result, outcome) = oneshot::channel();
    let start = VideoCommand::Start {
        config: recording(),
        descriptor: display(1920, 1080),
        result,
    };
    {
        // The offer waits for the sessions, which gives the user time to leave.
        let sessions = call.state.video.sessions.lock().await;
        let mut starting = Box::pin(video.handle_command(call.peer, &mut call.control, start));
        assert!(futures_util::poll!(&mut starting).is_pending());
        drop(outcome);
        drop(sessions);
        starting.await.unwrap();
    }

    let offer = Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await;
    let session_id = offer.session_id();
    assert_eq!(offer, VideoControl::offer(session_id, display(1920, 1080)));
    assert_eq!(
        Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await,
        VideoControl::stop(session_id, VideoTerminalReason::Stopped)
    );
    assert_eq!(
        terminal(&mut call.lifecycle, session_id)
            .await
            .terminal_reason,
        Some(VideoTerminalReason::Stopped)
    );
    drop(video);
    call.close().await;
}

/// Two stops of one share reach the call before its player has exited. One of them
/// stopped it, and the peer hears of it once.
#[tokio::test]
async fn a_second_stop_of_a_share_that_is_still_ending_finds_nothing_to_stop() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let session_id = VideoSessionId::new();
    let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
    assert_eq!(
        admit(&mut video, session_id, deadline).await,
        VideoControl::ready(session_id)
    );

    // Nothing between the two stops waits, so the player cannot exit before the second.
    let (first_result, first) = oneshot::channel();
    let (second_result, second) = oneshot::channel();
    for result in [first_result, second_result] {
        video
            .handle_command(
                call.peer,
                &mut call.control,
                VideoCommand::Stop { session_id, result },
            )
            .await
            .unwrap();
    }

    assert_eq!(first.await.unwrap(), VideoStopOutcome::Stopped);
    assert_eq!(second.await.unwrap(), VideoStopOutcome::NotFound);
    assert_eq!(
        Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await,
        VideoControl::stop(session_id, VideoTerminalReason::Stopped)
    );
    let next = start(&mut video, call.peer, &mut call.control).await;
    assert_eq!(
        Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await,
        VideoControl::offer(next, display(1920, 1080)),
        "the peer hears of the stop once"
    );
    drop(video);
    call.state.teardown().await;
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_offer_of_an_impossible_size_is_rejected_before_any_preparation() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let session_id = VideoSessionId::new();
    let offer = VideoEnvelope::seal(VideoControl::offer(session_id, display(0, 720)));

    assert_eq!(
        video.receive(&offer).await,
        Some(VideoControl::reject(
            session_id,
            VideoRejectReason::InvalidDescriptor
        ))
    );
    assert!(video.admission.is_none());
    assert!(call.lifecycle.try_recv().is_err(), "no session began");
    drop(video);
    call.close().await;
}

/// The peer repeats its offer, for example because it did not read the answer.
#[tokio::test(flavor = "multi_thread")]
async fn an_offer_repeated_after_its_admission_is_answered_as_ready_again() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let session_id = VideoSessionId::new();
    let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
    assert_eq!(
        admit(&mut video, session_id, deadline).await,
        VideoControl::ready(session_id)
    );

    let again = VideoEnvelope::seal(VideoControl::offer(session_id, display(1280, 720)));
    assert_eq!(
        video.receive(&again).await,
        Some(VideoControl::ready(session_id))
    );

    assert!(video.admission.is_none(), "playback is prepared once");
    let phases: Vec<_> = std::iter::from_fn(|| call.lifecycle.try_recv().ok())
        .map(|event| event.phase)
        .collect();
    assert_eq!(phases, [VideoPhase::Starting]);
    drop(video);
    call.state.teardown().await;
    call.close().await;
}

/// The session is torn down between the admission of a share and the start of its player.
#[tokio::test(flavor = "multi_thread")]
async fn a_share_stopped_before_its_player_starts_is_refused() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let session_id = VideoSessionId::new();
    let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
    let sessions = Arc::clone(&call.state.video);

    // The stop queues behind the admission and ahead of the player's installation.
    let held = sessions.sessions.lock().await;
    let mut admitting = Box::pin(admit(&mut video, session_id, deadline));
    assert!(futures_util::poll!(&mut admitting).is_pending());
    let mut stopping = Box::pin(sessions.stop(session_id, VideoTerminalReason::Teardown));
    assert!(futures_util::poll!(&mut stopping).is_pending());
    drop(held);
    let (reply, _) = tokio::join!(admitting, stopping);

    let refused = VideoRejectReason::SessionUnavailable;
    assert_eq!(reply, VideoControl::reject(session_id, refused));
    assert_eq!(
        terminal(&mut call.lifecycle, session_id)
            .await
            .terminal_reason,
        Some(VideoTerminalReason::Teardown)
    );
    drop(video);
    call.close().await;
}

/// The call ends in the moment the capture has been probed.
#[tokio::test]
async fn a_start_whose_call_ends_as_its_preparation_finishes_finds_no_session() {
    let (commands, receiver) = channel(1);
    let prepared = async move {
        drop(receiver);
        Ok((recording(), display(1920, 1080)))
    };

    let outcome = timeout(
        Duration::from_secs(5),
        prepare_video_start(commands, prepared),
    )
    .await
    .expect("the start is answered");

    assert_eq!(outcome, VideoStartOutcome::NoSession);
}
