use crate::engine::call::port::{CALL_VIDEO_CAPACITY, VideoCommand};
use crate::engine::messages::ProtocolMessage;
use crate::engine::session::{ControlWriter, SessionState, control_codec, read_message};
use crate::engine::video::call::CallVideo;
use crate::engine::video::platform::{Decoder, Device, Encoder, PlaybackConfig};
use crate::engine::video::{
    VIDEO_PROTOCOL_REVISION, VideoCodec, VideoControl, VideoEnvelope, VideoMediaDescriptor,
    VideoSessions,
};
use crate::types::{
    RecordingConfig, ScreenshareConfig, VideoLifecycleEvent, VideoPhase, VideoSessionId,
    VideoStartOutcome,
};
use iroh::PublicKey;
use iroh::endpoint::{Connection, RecvStream};
use speedy::{Readable, Writable};
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::sync::mpsc::{Receiver, UnboundedReceiver, channel, unbounded_channel};
use tokio::sync::oneshot;
use tokio::time::{Instant, timeout};
use tokio_util::codec::{FramedRead, LengthDelimitedCodec};

/// The local side of a direct call: session state, coordinator inputs, and the control wire.
pub(super) struct Coordinator {
    pub(super) client: iroh::Endpoint,
    pub(super) server: iroh::Endpoint,
    pub(super) remote: Connection,
    pub(super) local: Connection,
    pub(super) peer: PublicKey,
    pub(super) state: SessionState,
    pub(super) config: ScreenshareConfig,
    pub(super) lifecycle: UnboundedReceiver<VideoLifecycleEvent>,
    pub(super) control: ControlWriter,
    pub(super) peer_reads: Option<FramedRead<RecvStream, LengthDelimitedCodec>>,
}

impl Coordinator {
    pub(super) async fn connect() -> Self {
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
    pub(super) async fn peer_receives(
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

    pub(super) async fn close(self) {
        self.local.close(0u32.into(), b"finished");
        self.client.close().await;
        self.server.close().await;
    }
}

pub(in crate::engine) fn display(width: u32, height: u32) -> VideoMediaDescriptor {
    VideoMediaDescriptor::display(VideoCodec::H264, width, height)
}

pub(super) fn recording() -> RecordingConfig {
    RecordingConfig {
        encoder: Encoder::Libx264,
        device: Device::GdiGrab,
        bitrate: 2_500_000,
        framerate: 30,
        height: Some(720),
    }
}

/// Encodes a call message the way a newer peer would: its video body revision is unknown here.
pub(in crate::engine) fn from_newer_peer(control: VideoControl) -> Vec<u8> {
    let mut bytes = ProtocolMessage::video(control).write_to_vec().unwrap();
    // The message tag and session id precede the envelope's revision byte.
    bytes[20] = VIDEO_PROTOCOL_REVISION + 1;
    bytes
}

pub(super) fn newer_envelope(control: VideoControl) -> VideoEnvelope {
    let ProtocolMessage::Video { envelope } =
        ProtocolMessage::read_from_buffer(&from_newer_peer(control)).unwrap()
    else {
        unreachable!()
    };
    envelope
}

pub(in crate::engine) async fn iroh_pair()
-> (iroh::Endpoint, iroh::Endpoint, Connection, Connection) {
    let loopback_endpoint = || {
        iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
            .relay_mode(iroh::RelayMode::Disabled)
            .clear_ip_transports()
            .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .unwrap()
    };
    let server = loopback_endpoint()
        .alpns(vec![crate::engine::ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let client = loopback_endpoint().bind().await.unwrap();
    let (connection, inbound) =
        tokio::join!(client.connect(server.addr(), crate::engine::ALPN), async {
            server.accept().await.unwrap().await
        });
    (client, server, connection.unwrap(), inbound.unwrap())
}

/// A port with no senders. Tests drive a coordinator's commands directly.
pub(super) fn idle_port() -> Receiver<VideoCommand> {
    channel(CALL_VIDEO_CAPACITY).1
}

pub(super) async fn start(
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
pub(super) async fn admit(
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

pub(super) async fn terminal(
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
