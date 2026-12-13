//! The command port of one direct call. Each call opens a fresh port with its
//! own bounded chat and video queues, registered on its session under the call's
//! exact slot owner. Public operations reach the call only through a port that
//! is still open, so nothing queued for one call can reach the next.

use crate::internal::call::slot::{CallSlotSnapshot, CallSlotState};
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::error::{Error, ErrorKind};
use crate::internal::messages::{Attachment, ProtocolMessage};
use crate::internal::runtime::TelepathyCore;
use crate::internal::video::VideoMediaDescriptor;
use crate::types::{RecordingConfig, VideoSessionId, VideoStartOutcome, VideoStopOutcome};
use iroh::PublicKey;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::mpsc::{Receiver, Sender, channel};
use tokio::sync::oneshot;

/// Chat messages one call can hold before `send_chat` waits for the controller.
pub(crate) const CALL_CHAT_CAPACITY: usize = 8;
/// Video commands one call can hold before a request waits for the controller.
pub(crate) const CALL_VIDEO_CAPACITY: usize = 8;

#[derive(Debug)]
pub(crate) enum VideoCommand {
    Start {
        config: RecordingConfig,
        descriptor: VideoMediaDescriptor,
        result: oneshot::Sender<VideoStartOutcome>,
    },
    Stop {
        session_id: VideoSessionId,
        result: oneshot::Sender<VideoStopOutcome>,
    },
}

impl VideoCommand {
    /// Answers a command the call can no longer run with the outcome of a call
    /// that has already ended.
    pub(crate) fn settle_closed(self) {
        match self {
            VideoCommand::Start { result, .. } => {
                let _ = result.send(VideoStartOutcome::NoSession);
            }
            VideoCommand::Stop { result, .. } => {
                let _ = result.send(VideoStopOutcome::NotFound);
            }
        }
    }
}

/// A chat message accepted for one call, written by that call's controller.
#[derive(Debug)]
pub(crate) struct OutgoingChat {
    text: String,
    attachments: Vec<Attachment>,
}

impl OutgoingChat {
    pub(crate) fn new(text: String, attachments: Vec<Attachment>) -> Self {
        Self { text, attachments }
    }

    pub(crate) fn into_message(self) -> ProtocolMessage {
        ProtocolMessage::Chat {
            text: self.text,
            attachments: self.attachments,
        }
    }
}

/// The sending half of a call's port.
#[derive(Clone, Debug)]
pub(crate) struct CallPort {
    owner: CallSlotSnapshot,
    chat: Sender<OutgoingChat>,
    video: Sender<VideoCommand>,
}

/// The receiving half of a call's port, held by the call's controller.
#[derive(Debug)]
pub(crate) struct CallInbox {
    pub(crate) chat: Receiver<OutgoingChat>,
    pub(crate) video: Receiver<VideoCommand>,
}

impl CallPort {
    /// Opens a port for the call that owns `owner`.
    pub(crate) fn open(owner: CallSlotSnapshot) -> (Self, CallInbox) {
        let (chat, chat_receiver) = channel(CALL_CHAT_CAPACITY);
        let (video, video_receiver) = channel(CALL_VIDEO_CAPACITY);
        (
            Self { owner, chat, video },
            CallInbox {
                chat: chat_receiver,
                video: video_receiver,
            },
        )
    }

    pub(crate) fn owner(&self) -> CallSlotSnapshot {
        self.owner
    }

    /// Whether the controller still admits commands. Closing either queue closes
    /// the port.
    pub(crate) fn is_open(&self) -> bool {
        !self.chat.is_closed() && !self.video.is_closed()
    }

    pub(crate) fn video(&self) -> Sender<VideoCommand> {
        self.video.clone()
    }

    /// Queues chat for this call. A send that waits for capacity fails with
    /// `NoActiveCall` as soon as the call closes its port.
    pub(crate) async fn send_chat(&self, chat: OutgoingChat) -> Result<(), Error> {
        select! {
            biased;
            _ = self.chat.closed() => Err(ErrorKind::NoActiveCall.into()),
            sent = self.chat.send(chat) => sent.map_err(|_| ErrorKind::NoActiveCall.into()),
        }
    }
}

impl<C, H> TelepathyCore<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// The open port of the direct call with `peer`. The slot must hold that call
    /// and the current session for `peer` must have registered a port for the
    /// same owner that it has not closed.
    pub(crate) async fn call_port(&self, peer: PublicKey) -> Option<CallPort> {
        let owner = self.core_state.call_slot.snapshot().ok()?;
        if owner.state != CallSlotState::ActiveDirect || owner.direct_peer != Some(peer) {
            return None;
        }
        self.session(&peer).await?.call_port(owner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::video::VideoCodec;
    use crate::internal::video::platform::{Device, Encoder};
    use iroh::SecretKey;

    fn owner(generation: u64) -> CallSlotSnapshot {
        CallSlotSnapshot {
            state: CallSlotState::ActiveDirect,
            direct_peer: Some(SecretKey::generate().public()),
            generation,
        }
    }

    fn chat(text: &str) -> OutgoingChat {
        OutgoingChat::new(text.to_string(), Vec::new())
    }

    #[tokio::test]
    async fn closing_the_inbox_fails_a_send_waiting_for_capacity() {
        let (port, mut inbox) = CallPort::open(owner(7));
        for index in 0..CALL_CHAT_CAPACITY {
            port.send_chat(chat(&format!("Takt {index} — ♩ = 96")))
                .await
                .unwrap();
        }
        let blocked = port.send_chat(chat("Letzte Zeile, wartet auf Platz"));
        tokio::pin!(blocked);
        assert!(futures_util::poll!(&mut blocked).is_pending());

        inbox.chat.close();

        assert!(matches!(
            blocked.await.map_err(|error| error.kind),
            Err(ErrorKind::NoActiveCall)
        ));
        assert!(!port.is_open());
        let mut queued = 0;
        while inbox.chat.try_recv().is_ok() {
            queued += 1;
        }
        assert_eq!(queued, CALL_CHAT_CAPACITY);
        assert!(matches!(
            port.send_chat(chat("nach dem Auflegen"))
                .await
                .map_err(|error| error.kind),
            Err(ErrorKind::NoActiveCall)
        ));
    }

    #[tokio::test]
    async fn settling_answers_queued_video_commands_as_an_ended_call() {
        let (port, mut inbox) = CallPort::open(owner(3));
        let (start, started) = oneshot::channel();
        let (stop, stopped) = oneshot::channel();
        let video = port.video();
        video
            .send(VideoCommand::Start {
                config: RecordingConfig {
                    encoder: Encoder::Libx264,
                    device: Device::GdiGrab,
                    bitrate: 2_500_000,
                    framerate: 30,
                    height: Some(1080),
                },
                descriptor: VideoMediaDescriptor::display(VideoCodec::H264, 1920, 1080),
                result: start,
            })
            .await
            .unwrap();
        video
            .send(VideoCommand::Stop {
                session_id: VideoSessionId::new(),
                result: stop,
            })
            .await
            .unwrap();

        inbox.video.close();
        while let Ok(command) = inbox.video.try_recv() {
            command.settle_closed();
        }

        assert_eq!(started.await.unwrap(), VideoStartOutcome::NoSession);
        assert_eq!(stopped.await.unwrap(), VideoStopOutcome::NotFound);
        assert!(video.is_closed());
    }
}
