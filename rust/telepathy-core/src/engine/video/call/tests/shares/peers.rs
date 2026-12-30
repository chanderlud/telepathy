use crate::engine::call::port::{CALL_VIDEO_CAPACITY, VideoCommand};
use crate::engine::session::messages::ProtocolMessage;
use crate::engine::session::{ControlWriter, control_codec, read_message};
use crate::engine::tests::iroh_pair;
use crate::engine::video::call::tests::coordinator::recording;
use crate::engine::video::call::tests::display;
use crate::engine::video::call::{CallVideo, prepare_video_start};
use crate::engine::video::{VideoControl, VideoSessions};
use crate::types::{
    RecordingConfig, ScreenshareConfig, VideoLifecycleEvent, VideoPhase, VideoSessionId,
    VideoStartOutcome, VideoStopOutcome, VideoTerminalReason,
};
use iroh::endpoint::Connection;
use std::sync::Arc;
use std::time::Duration;
use tokio::select;
use tokio::sync::mpsc::{Sender, UnboundedReceiver, channel, unbounded_channel};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_util::codec::FramedRead;

/// One peer of a direct call, whose task does what the call controller does for video.
pub(super) struct Peer {
    commands: Sender<VideoCommand>,
    pub(super) lifecycle: UnboundedReceiver<VideoLifecycleEvent>,
    end_call: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl Peer {
    fn new(connection: Connection) -> Self {
        let (commands, receiver) = channel(CALL_VIDEO_CAPACITY);
        let (events, lifecycle) = unbounded_channel();
        let (end_call, mut ended) = oneshot::channel();
        let task = tokio::spawn(async move {
            let peer = connection.remote_id();
            let sessions = Arc::new(VideoSessions::new(peer.to_string(), events));
            let config = ScreenshareConfig::default();
            let mut send =
                ControlWriter::new(connection.clone(), connection.open_uni().await.unwrap());
            // The other side sees the control stream once something is written to it.
            let ignored = VideoControl::ready(VideoSessionId::new());
            send.enqueue(&ProtocolMessage::video(ignored)).unwrap();
            let controls = connection.accept_uni().await.unwrap();
            let mut controls = FramedRead::new(controls, control_codec());
            let mut video = CallVideo::new(&sessions, &config, &connection, receiver);
            loop {
                select! {
                    biased;
                    _ = &mut ended => break,
                    action = video.next_action() => {
                        if video.apply(action, peer, &mut send).await.is_err() {
                            break;
                        }
                    }
                    message = read_message(&mut controls) => {
                        let Ok(ProtocolMessage::Video { envelope }) = message else {
                            break;
                        };
                        if let Some(reply) = video.receive(&envelope).await {
                            _ = send.enqueue(&ProtocolMessage::video(reply));
                        }
                    }
                }
            }
            video.close_commands();
            video.shut_down().await;
        });
        Self {
            commands,
            lifecycle,
            end_call,
            task,
        }
    }

    pub(super) async fn share(&self, bitrate: u32) -> VideoSessionId {
        let config = RecordingConfig {
            bitrate,
            ..recording()
        };
        let prepared = async { Ok((config, display(1280, 720))) };
        match prepare_video_start(self.commands.clone(), prepared).await {
            VideoStartOutcome::Requested(identity) => identity.session_id,
            other => panic!("the share does not start: {other:?}"),
        }
    }

    pub(super) async fn stop(&self, session_id: VideoSessionId) -> VideoStopOutcome {
        let (result, outcome) = oneshot::channel();
        let stop = VideoCommand::Stop { session_id, result };
        self.commands.send(stop).await.unwrap();
        timeout(Duration::from_secs(5), outcome)
            .await
            .expect("the stop is answered")
            .unwrap()
    }

    /// Takes events up to the one that brings `session_id` to `phase`.
    pub(super) async fn reaches(
        &mut self,
        session_id: VideoSessionId,
        phase: VideoPhase,
    ) -> VideoLifecycleEvent {
        timeout(Duration::from_secs(15), async {
            loop {
                let event = self.lifecycle.recv().await.unwrap();
                if event.identity.session_id != session_id {
                    continue;
                }
                if event.phase == phase {
                    return event;
                }
                assert_ne!(event.phase, VideoPhase::Terminal, "{event:?}");
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the session reaches {phase:?}"))
    }

    pub(super) async fn ends(&mut self, session_id: VideoSessionId) -> Option<VideoTerminalReason> {
        self.reaches(session_id, VideoPhase::Terminal)
            .await
            .terminal_reason
    }

    /// Ends the call and returns the events nobody has taken.
    async fn hang_up(mut self) -> Vec<VideoLifecycleEvent> {
        _ = self.end_call.send(());
        timeout(Duration::from_secs(5), self.task)
            .await
            .expect("the call ends")
            .unwrap();
        std::iter::from_fn(|| self.lifecycle.try_recv().ok()).collect()
    }
}

pub(super) struct Call {
    endpoints: [iroh::Endpoint; 2],
    pub(super) connection: Connection,
    pub(super) alice: Peer,
    pub(super) bob: Peer,
}

impl Call {
    pub(super) async fn connect() -> Self {
        let (client, server, outbound, inbound) = iroh_pair().await;
        Self {
            endpoints: [client, server],
            connection: outbound.clone(),
            alice: Peer::new(outbound),
            bob: Peer::new(inbound),
        }
    }

    pub(super) async fn end(self) -> [Vec<VideoLifecycleEvent>; 2] {
        let left = [self.alice.hang_up().await, self.bob.hang_up().await];
        for endpoint in self.endpoints {
            endpoint.close().await;
        }
        left
    }
}
