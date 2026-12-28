//! The command port of one direct call. Each call opens its own, so nothing queued for
//! one call can reach the next.

use crate::internal::call::slot::CallSlot;
use crate::internal::call::slot::{CallId, CallSlotState};
use crate::internal::directory::CurrentDirectory;
use crate::internal::error::{Error, ErrorKind};
use crate::internal::messages::{Attachment, ProtocolMessage};
use crate::internal::video::VideoMediaDescriptor;
use crate::types::{RecordingConfig, VideoSessionId, VideoStartOutcome, VideoStopOutcome};
use iroh::PublicKey;
use std::sync::Arc;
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
    owner: CallId,
    chat: Sender<OutgoingChat>,
    video: Sender<VideoCommand>,
}

impl CallPort {
    pub(crate) fn open(owner: CallId) -> (Self, CallInbox) {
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

    pub(crate) fn owner(&self) -> CallId {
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

/// The receiving half of a call's port, held by the call's controller.
#[derive(Debug)]
pub(crate) struct CallInbox {
    pub(crate) chat: Receiver<OutgoingChat>,
    pub(crate) video: Receiver<VideoCommand>,
}

/// How public chat and video requests reach the active direct call.
#[derive(Clone)]
pub(crate) struct CallPorts {
    pub(super) call_slot: CallSlot,
    directories: Arc<CurrentDirectory>,
}

impl CallPorts {
    pub(crate) fn new(call_slot: CallSlot, directories: Arc<CurrentDirectory>) -> Self {
        Self {
            call_slot,
            directories,
        }
    }

    /// The port of the direct call with `peer`, if the current session has it open for
    /// the call that holds the slot.
    pub(crate) async fn open_port(&self, peer: PublicKey) -> Option<CallPort> {
        let call = self.call_slot.snapshot();
        if call.state != CallSlotState::ActiveDirect || call.direct_peer != Some(peer) {
            return None;
        }
        self.directories.session(&peer).await?.call_port(call.id())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::video::VideoCodec;
    use crate::internal::video::platform::{Device, Encoder};

    fn chat(text: &str) -> OutgoingChat {
        OutgoingChat::new(text.to_string(), Vec::new())
    }

    #[tokio::test]
    async fn closing_the_inbox_fails_a_send_waiting_for_capacity() {
        let (port, mut inbox) = CallPort::open(CallId(7));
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

    /// A request must not wait forever for a call that ended before it was run.
    #[test]
    fn a_video_command_of_a_call_that_ended_gets_its_answer() {
        let (result, mut started) = oneshot::channel();
        VideoCommand::Start {
            config: RecordingConfig {
                encoder: Encoder::Libx264,
                device: Device::GdiGrab,
                bitrate: 2_500_000,
                framerate: 30,
                height: Some(720),
            },
            descriptor: VideoMediaDescriptor::display(VideoCodec::Av1, 640, 480),
            result,
        }
        .settle_closed();
        assert_eq!(started.try_recv(), Ok(VideoStartOutcome::NoSession));

        let (result, mut stopped) = oneshot::channel();
        VideoCommand::Stop {
            session_id: VideoSessionId([0x2a; 16]),
            result,
        }
        .settle_closed();
        assert_eq!(stopped.try_recv(), Ok(VideoStopOutcome::NotFound));
    }
}
