use super::{CallVideo, PendingOffer};
use crate::engine::Result;
use crate::engine::call::port::VideoCommand;
use crate::engine::runtime::spawn_task;
use crate::engine::session::ControlWriter;
use crate::engine::session::messages::ProtocolMessage;
use crate::engine::video::{VIDEO_NEGOTIATION_TIMEOUT, VideoControl};
use crate::types::{
    VideoSessionIdentity, VideoStartOutcome, VideoStopOutcome, VideoTerminalReason,
};
use iroh::PublicKey;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

impl CallVideo<'_> {
    pub(super) async fn handle_command(
        &mut self,
        peer: PublicKey,
        send: &mut ControlWriter,
        command: VideoCommand,
    ) -> Result<()> {
        match command {
            VideoCommand::Start {
                config,
                descriptor,
                result,
            } => {
                if result.is_closed() {
                    return Ok(());
                }
                let Some(offer) = self.sessions.start_local(descriptor).await else {
                    let _ = result.send(VideoStartOutcome::AlreadyActive);
                    return Ok(());
                };
                let session_id = offer.session_id();
                let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
                if let Err(error) = send.enqueue(&ProtocolMessage::video(offer)) {
                    self.sessions
                        .stop(session_id, VideoTerminalReason::Failed)
                        .await;
                    let _ = result.send(VideoStartOutcome::Failed(VideoTerminalReason::Failed));
                    return Err(error);
                }
                let identity = VideoSessionIdentity {
                    peer_id: peer.to_string(),
                    session_id,
                };
                if result.send(VideoStartOutcome::Requested(identity)).is_ok() {
                    self.offers = Some(PendingOffer {
                        session_id,
                        config,
                        deadline,
                    });
                    return Ok(());
                }
                // The caller went away after the offer was queued. Withdraw it.
                self.sessions
                    .stop(session_id, VideoTerminalReason::Stopped)
                    .await;
                let withdraw = VideoControl::stop(session_id, VideoTerminalReason::Stopped);
                send.enqueue(&ProtocolMessage::video(withdraw))?;
            }
            VideoCommand::Stop { session_id, result } => {
                let stopping = self
                    .sessions
                    .begin_stop(session_id, VideoTerminalReason::Stopped)
                    .await;
                self.offers.take_if(|offer| offer.session_id == session_id);
                let Some(stopping) = stopping else {
                    let _ = result.send(VideoStopOutcome::NotFound);
                    return Ok(());
                };
                let first = stopping.is_first();
                // The user hears that the share stopped once its process has exited. The
                // call goes on meanwhile.
                spawn_task(async move {
                    stopping.finished().await;
                    let _ = result.send(if first {
                        VideoStopOutcome::Stopped
                    } else {
                        VideoStopOutcome::NotFound
                    });
                });
                if first {
                    let control = VideoControl::stop(session_id, VideoTerminalReason::Stopped);
                    send.enqueue(&ProtocolMessage::video(control))?;
                }
            }
        }
        Ok(())
    }
}
