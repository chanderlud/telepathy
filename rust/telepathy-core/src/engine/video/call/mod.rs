//! Video negotiation and media workers for a single direct call.

mod commands;
mod negotiation;
mod requests;
mod worker;

use crate::engine::Result;
use crate::engine::call::port::VideoCommand;
use crate::engine::session::ControlWriter;
use crate::engine::session::messages::ProtocolMessage;
use crate::engine::video::platform::PlaybackConfig;
pub(in crate::engine) use crate::engine::video::sessions::session_video;
use crate::engine::video::transport::{InboundStream, InboundStreams};
use crate::engine::video::{VideoControl, VideoMediaDescriptor, VideoSessions};
use crate::types::{
    RecordingConfig, ScreenshareConfig, VideoSessionId, VideoTerminalReason, VideoUnavailable,
};
use futures_util::future::BoxFuture;
use iroh::{
    PublicKey,
    endpoint::{Connection, RecvStream},
};
#[cfg(test)]
pub(in crate::engine) use requests::prepare_video_start;
use std::sync::Arc;
use tokio::select;
use tokio::sync::mpsc::{Receiver, UnboundedReceiver, UnboundedSender, unbounded_channel};
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until};
use tracing::debug;
#[cfg(target_family = "wasm")]
use wasmtimer::{std::Instant, tokio::sleep_until};

/// A local offer waiting for the peer's Ready.
struct PendingOffer {
    session_id: VideoSessionId,
    config: RecordingConfig,
    deadline: Instant,
}

/// A remote offer whose playback is being prepared.
struct VideoAdmission<'a> {
    session_id: VideoSessionId,
    descriptor: VideoMediaDescriptor,
    deadline: Instant,
    prepare: BoxFuture<'a, std::result::Result<PlaybackConfig, VideoUnavailable>>,
}

pub(in crate::engine) enum VideoAction {
    Command(VideoCommand),
    Expire(VideoSessionId),
    Prepared(
        VideoSessionId,
        VideoMediaDescriptor,
        Instant,
        std::result::Result<PlaybackConfig, VideoUnavailable>,
    ),
    Accepted(std::result::Result<RecvStream, iroh::endpoint::ConnectionError>),
    Identified(InboundStream),
    Ended(VideoSessionId, VideoTerminalReason),
}

/// Owns video negotiation, deadlines, and media stream routing for one active direct call.
pub(in crate::engine) struct CallVideo<'a> {
    commands: Receiver<VideoCommand>,
    sessions: &'a Arc<VideoSessions>,
    config: &'a ScreenshareConfig,
    connection: &'a Connection,
    offers: Option<PendingOffer>,
    admission: Option<VideoAdmission<'a>>,
    streams: InboundStreams,
    accepting: bool,
    ended: UnboundedSender<(VideoSessionId, VideoTerminalReason)>,
    ended_receiver: UnboundedReceiver<(VideoSessionId, VideoTerminalReason)>,
}

impl<'a> CallVideo<'a> {
    /// Coordinates video for a call whose port delivers `commands`.
    pub(in crate::engine) fn new(
        sessions: &'a Arc<VideoSessions>,
        config: &'a ScreenshareConfig,
        connection: &'a Connection,
        commands: Receiver<VideoCommand>,
    ) -> Self {
        let (ended, ended_receiver) = unbounded_channel();
        Self {
            commands,
            sessions,
            config,
            connection,
            offers: None,
            admission: None,
            streams: InboundStreams::new(),
            accepting: true,
            ended,
            ended_receiver,
        }
    }

    /// Stops admitting video commands and answers the ones already queued as a
    /// call that has ended.
    pub(in crate::engine) fn close_commands(&mut self) {
        self.commands.close();
        while let Ok(command) = self.commands.try_recv() {
            command.settle_closed();
        }
    }

    /// Ends video for a call whose controller has exited, and waits until every worker
    /// has joined.
    pub(in crate::engine) async fn shut_down(mut self) {
        // Dropping the admission drops its preparation future.
        if let Some(admission) = self.admission.take() {
            debug!(
                event = "video_preparation_abandoned_at_call_end",
                video.session = ?admission.session_id
            );
        }
        self.sessions.stop_all(VideoTerminalReason::Teardown).await;
    }

    pub(in crate::engine) async fn next_action(&mut self) -> VideoAction {
        let Self {
            commands,
            connection,
            offers,
            admission,
            streams,
            accepting,
            ended_receiver,
            ..
        } = self;
        let expiry = offers
            .as_ref()
            .map(|offer| (offer.session_id, offer.deadline));
        select! {
            biased;
            session_id = async move {
                match expiry {
                    Some((session_id, deadline)) => {
                        sleep_until(deadline).await;
                        session_id
                    }
                    None => std::future::pending().await,
                }
            } => VideoAction::Expire(session_id),
            prepared = async { admission.as_mut().expect("guarded").prepare.as_mut().await }, if admission.is_some() => {
                let admission = admission.take().expect("completed admission");
                VideoAction::Prepared(admission.session_id, admission.descriptor, admission.deadline, prepared)
            }
            Some((session_id, reason)) = ended_receiver.recv() => VideoAction::Ended(session_id, reason),
            accepted = connection.accept_uni(), if *accepting && streams.can_read_more() => {
                VideoAction::Accepted(accepted)
            }
            Some(identified) = streams.next_identified(), if streams.is_reading() => {
                VideoAction::Identified(identified)
            }
            Some(command) = commands.recv() => VideoAction::Command(command),
        }
    }

    pub(in crate::engine) async fn apply(
        &mut self,
        action: VideoAction,
        peer: PublicKey,
        send: &mut ControlWriter,
    ) -> Result<()> {
        let reply = match action {
            VideoAction::Command(command) => return self.handle_command(peer, send, command).await,
            VideoAction::Expire(session_id) => {
                self.offers.take_if(|offer| offer.session_id == session_id);
                self.sessions
                    .expire_offer(session_id)
                    .await
                    .map(|_| VideoControl::stop(session_id, VideoTerminalReason::Failed))
            }
            VideoAction::Prepared(session_id, descriptor, deadline, prepared) => Some(
                self.finish_admission(session_id, descriptor, deadline, prepared)
                    .await,
            ),
            VideoAction::Accepted(Ok(stream)) => {
                self.streams.read(stream);
                None
            }
            VideoAction::Accepted(Err(_)) => {
                // The connection is closing; the call controller observes that on its own.
                self.accepting = false;
                None
            }
            VideoAction::Identified(stream) => {
                self.streams.route(stream);
                None
            }
            // A worker ended without a local stop request, so tell the peer.
            VideoAction::Ended(session_id, reason) => Some(VideoControl::stop(session_id, reason)),
        };
        if let Some(control) = reply {
            send.enqueue(&ProtocolMessage::video(control))?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(in crate::engine) mod tests;
