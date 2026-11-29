//! Video negotiation and prepared worker configuration for a single direct call.
use super::{
    CallSlotSnapshot, CallSlotState, CoreCallbacks, Instant, Result, ScreenshareConfig,
    SessionState, TelepathyCore, sleep_until, write_message,
};
use crate::internal::messages::ProtocolMessage;
use crate::internal::state::VideoCommand;
use crate::internal::utils::spawn_task;
use crate::internal::video::platform::PlaybackConfig;
use crate::internal::video::transport::{run_receiver, run_sender};
use crate::internal::video::{
    VIDEO_NEGOTIATION_TIMEOUT, VideoAttempt, VideoControl, VideoLaunch, VideoMediaDescriptor,
    VideoOffer, VideoPreamble, VideoRejectReason, VideoSlot, VideoSlotEffect,
};
use crate::types::{
    RecordingConfig, VideoSessionIdentity, VideoStartOutcome, VideoStopOutcome, VideoUnavailable,
};
use crate::types::{VideoSessionId, VideoSource, VideoTerminalReason};
use futures_util::future::BoxFuture;
use iroh::{
    PublicKey,
    endpoint::{Connection, SendStream},
};
use std::sync::Arc;
use telepathy_audio::devices::AudioHost;
use tokio::{
    select,
    sync::{
        mpsc::{Receiver, Sender, unbounded_channel},
        oneshot,
    },
};
use tokio_util::codec::{FramedWrite, LengthDelimitedCodec};
use tracing::instrument;

impl<C, H> TelepathyCore<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(super) fn session_video_slot(&self, peer: PublicKey) -> VideoSlot {
        let (events, mut video_events) = unbounded_channel();
        let callbacks = Arc::clone(&self.callbacks);
        spawn_task(async move {
            while let Some(event) = video_events.recv().await {
                callbacks.video_lifecycle(event).await;
            }
        });
        VideoSlot::new(peer.to_string(), events)
    }

    async fn direct_video_commands(&self, peer: PublicKey) -> Option<Sender<VideoCommand>> {
        let owner = self.core_state.call_slot.snapshot().ok()?;
        if owner.state != CallSlotState::ActiveDirect || owner.direct_peer != Some(peer) {
            return None;
        }
        let state = self.session_states.read().await.get(&peer)?.clone();
        state.video_commands(owner).await
    }

    pub(crate) async fn active_video_session(
        &self,
        peer: PublicKey,
    ) -> Option<crate::types::VideoLifecycleEvent> {
        let commands = self.direct_video_commands(peer).await?;
        let (result, response) = oneshot::channel();
        commands
            .send(VideoCommand::ActiveSession(result))
            .await
            .ok()?;
        response.await.ok().flatten()
    }

    #[instrument(name = "video", skip_all)]
    pub(crate) async fn request_video_source(
        &self,
        peer: PublicKey,
        source: VideoSource,
    ) -> VideoStartOutcome {
        let Some(commands) = self.direct_video_commands(peer).await else {
            return VideoStartOutcome::NoSession;
        };
        prepare_video_start(
            commands,
            self.core_state
                .screenshare_config
                .prepare_video_sender(source),
        )
        .await
    }

    pub(crate) async fn stop_video_source(
        &self,
        peer: PublicKey,
        session_id: VideoSessionId,
    ) -> VideoStopOutcome {
        let Some(commands) = self.direct_video_commands(peer).await else {
            return VideoStopOutcome::NotFound;
        };
        let (result, outcome) = tokio::sync::oneshot::channel();
        if commands
            .send(VideoCommand::Stop { session_id, result })
            .await
            .is_err()
        {
            return VideoStopOutcome::NotFound;
        }
        outcome.await.unwrap_or(VideoStopOutcome::NotFound)
    }
}

async fn prepare_video_start(
    commands: Sender<VideoCommand>,
    preparation: impl Future<
        Output = std::result::Result<(RecordingConfig, VideoMediaDescriptor), VideoUnavailable>,
    >,
) -> VideoStartOutcome {
    let prepared = select! {
        biased;
        _ = commands.closed() => return VideoStartOutcome::NoSession,
        prepared = preparation => prepared,
    };
    let (config, descriptor) = match prepared {
        Ok((config, descriptor)) if descriptor.is_valid() => (config, descriptor),
        Ok(_) => {
            return VideoStartOutcome::Unavailable(VideoUnavailable::ConfigurationUnavailable);
        }
        Err(reason) => return VideoStartOutcome::Unavailable(reason),
    };
    let (result, outcome) = tokio::sync::oneshot::channel();
    if commands
        .send(VideoCommand::Start {
            config,
            descriptor,
            result,
        })
        .await
        .is_err()
    {
        return VideoStartOutcome::NoSession;
    }
    outcome.await.unwrap_or(VideoStartOutcome::NoSession)
}

async fn wait_for_video_negotiation_deadline(deadline: Option<Instant>) {
    if let Some(deadline) = deadline {
        sleep_until(deadline).await;
    } else {
        std::future::pending().await
    }
}

/// Owns prepared configurations and deadlines for one active direct call.
pub(super) struct CallVideo<'a> {
    commands: Receiver<VideoCommand>,
    slot: &'a Arc<VideoSlot>,
    config: &'a ScreenshareConfig,
    connection: &'a Connection,
    local_offer_wins: bool,
    sender: Option<WaitingVideoSender>,
    admission: Option<VideoAdmission<'a>>,
}

struct WaitingVideoSender {
    attempt: VideoAttempt,
    config: RecordingConfig,
    deadline: Instant,
}

struct VideoAdmission<'a> {
    offer: VideoOffer,
    deadline: Instant,
    prepare: BoxFuture<'a, std::result::Result<PlaybackConfig, VideoUnavailable>>,
}

enum VideoWorkerConfig {
    Sender(RecordingConfig),
    Receiver(PlaybackConfig),
}

pub(super) enum VideoAction {
    Command(VideoCommand),
    Expire(VideoAttempt),
    Prepared(
        VideoOffer,
        Instant,
        std::result::Result<PlaybackConfig, VideoUnavailable>,
    ),
}

impl<'a> CallVideo<'a> {
    pub(super) async fn new(
        state: &'a SessionState,
        config: &'a ScreenshareConfig,
        connection: &'a Connection,
        owner: CallSlotSnapshot,
        local_offer_wins: bool,
    ) -> Self {
        Self {
            commands: state.open_video_commands(owner).await,
            slot: &state.video_slot,
            config,
            connection,
            local_offer_wins,
            sender: None,
            admission: None,
        }
    }

    pub(super) async fn next_action(&mut self) -> VideoAction {
        select! {
            biased;
            _ = wait_for_video_negotiation_deadline(self.sender.as_ref().map(|sender| sender.deadline)) => {
                VideoAction::Expire(self.sender.take().expect("deadline belongs to waiting sender").attempt)
            }
            prepared = async { self.admission.as_mut().unwrap().prepare.as_mut().await }, if self.admission.is_some() => {
                let admission = self.admission.take().expect("completed admission");
                VideoAction::Prepared(admission.offer, admission.deadline, prepared)
            }
            Some(command) = self.commands.recv() => VideoAction::Command(command),
        }
    }

    pub(super) async fn apply(
        &mut self,
        action: VideoAction,
        peer: PublicKey,
        send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
    ) -> Result<()> {
        match action {
            VideoAction::Command(command) => self.handle_command(peer, send, command).await,
            VideoAction::Expire(attempt) => {
                self.slot.expire_waiting_ready(attempt).await;
                Ok(())
            }
            VideoAction::Prepared(offer, deadline, prepared) => {
                let control = self.finish_admission(offer, deadline, prepared).await;
                write_message(send, &ProtocolMessage::Video { control }).await
            }
        }
    }

    async fn handle_command(
        &mut self,
        peer: PublicKey,
        send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
        command: VideoCommand,
    ) -> Result<()> {
        match command {
            VideoCommand::ActiveSession(result) => {
                let _ = result.send(self.slot.active_session().await);
            }
            VideoCommand::Start {
                config,
                descriptor,
                result,
            } => {
                if result.is_closed() {
                    return Ok(());
                }
                let Some((attempt, control)) = self.slot.start_local(descriptor).await else {
                    let _ = result.send(VideoStartOutcome::AlreadyActive);
                    return Ok(());
                };
                let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
                if let Err(error) = write_message(send, &ProtocolMessage::Video { control }).await {
                    self.slot
                        .cancel_and_join(attempt, VideoTerminalReason::Failed)
                        .await;
                    let _ = result.send(VideoStartOutcome::Failed(VideoTerminalReason::Failed));
                    return Err(error);
                }
                let waiting = WaitingVideoSender {
                    attempt,
                    config,
                    deadline,
                };
                if let Some(control) = self.confirm_offer(peer, waiting, result).await {
                    write_message(send, &ProtocolMessage::Video { control }).await?;
                }
            }
            VideoCommand::Stop { session_id, result } => {
                if self
                    .slot
                    .stop_session(session_id, VideoTerminalReason::Stopped)
                    .await
                    .is_none()
                {
                    let _ = result.send(VideoStopOutcome::NotFound);
                    return Ok(());
                }
                self.forget_sender(session_id);
                let control = VideoControl::stop(session_id, VideoTerminalReason::Stopped);
                let sent = write_message(send, &ProtocolMessage::Video { control }).await;
                let _ = result.send(VideoStopOutcome::Stopped);
                sent?;
            }
        }
        Ok(())
    }

    async fn confirm_offer(
        &mut self,
        peer: PublicKey,
        waiting: WaitingVideoSender,
        result: oneshot::Sender<VideoStartOutcome>,
    ) -> Option<VideoControl> {
        let identity = VideoSessionIdentity {
            peer_id: peer.to_string(),
            session_id: waiting.attempt.session_id(),
        };
        if result.send(VideoStartOutcome::Requested(identity)).is_ok() {
            self.sender = Some(waiting);
            return None;
        }
        // The peer already has the offer. Withdraw that exact attempt before handling Ready.
        self.slot
            .cancel_and_join(waiting.attempt, VideoTerminalReason::Stopped)
            .await;
        Some(VideoControl::stop(
            waiting.attempt.session_id(),
            VideoTerminalReason::Stopped,
        ))
    }

    fn forget_sender(&mut self, id: VideoSessionId) {
        if self
            .sender
            .as_ref()
            .is_some_and(|sender| sender.attempt.session_id() == id)
        {
            self.sender = None;
        }
    }

    pub(super) async fn receive(&mut self, control: VideoControl) -> Option<VideoControl> {
        if let VideoControl::Offer(offer) = control {
            if let Some(reply) = self.slot.offer_reply(offer, self.local_offer_wins).await {
                return Some(reply);
            }
            if let Some(admission) = &self.admission {
                if admission.offer == offer {
                    return None;
                }
                // Only one offer can be admitted. A different offer must receive its own response.
                return Some(VideoControl::reject(
                    control.session_id(),
                    VideoRejectReason::SessionUnavailable,
                ));
            }
            let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
            let config = self.config;
            self.admission = Some(VideoAdmission {
                offer,
                deadline,
                prepare: Box::pin(async move {
                    select! {
                        biased;
                        _ = sleep_until(deadline) => Err(VideoUnavailable::RuntimeUnavailable),
                        prepared = config.prepare_video_receiver(offer.descriptor()) => prepared,
                    }
                }),
            });
            return None;
        }

        if matches!(control, VideoControl::Stop { .. })
            && self.admission.as_ref().is_some_and(|admission| {
                VideoControl::Offer(admission.offer).session_id() == control.session_id()
            })
        {
            self.admission = None;
        }
        match self.slot.receive(control, self.local_offer_wins).await {
            VideoSlotEffect::Launch(launch) => {
                if self
                    .sender
                    .as_ref()
                    .is_some_and(|sender| sender.attempt == launch.attempt())
                {
                    let sender = self.sender.take().unwrap();
                    self.launch(
                        launch,
                        VideoWorkerConfig::Sender(sender.config),
                        sender.deadline,
                    )
                    .await;
                }
            }
            VideoSlotEffect::Terminal(event) => self.forget_sender(event.identity.session_id),
            VideoSlotEffect::Ignored => {}
            _ => unreachable!("only an offer can produce a video control reply"),
        }
        None
    }

    async fn finish_admission(
        &mut self,
        offer: VideoOffer,
        deadline: Instant,
        prepared: std::result::Result<PlaybackConfig, VideoUnavailable>,
    ) -> VideoControl {
        let control = VideoControl::Offer(offer);
        let playback = match prepared {
            Ok(playback) if Instant::now() < deadline => playback,
            failed => {
                let reason = match failed {
                    Err(VideoUnavailable::FormatUnavailable(_)) => {
                        VideoRejectReason::UnsupportedCodec
                    }
                    Err(VideoUnavailable::SourceUnavailable(_)) => {
                        VideoRejectReason::UnsupportedSource
                    }
                    _ => VideoRejectReason::SessionUnavailable,
                };
                return VideoControl::reject(control.session_id(), reason);
            }
        };
        match self.slot.receive(control, self.local_offer_wins).await {
            VideoSlotEffect::SendAndLaunch(reply, launch) => {
                // A winning crossed offer displaces the waiting local sender.
                self.sender = None;
                if self
                    .launch(launch, VideoWorkerConfig::Receiver(playback), deadline)
                    .await
                {
                    reply
                } else {
                    VideoControl::reject(
                        control.session_id(),
                        VideoRejectReason::SessionUnavailable,
                    )
                }
            }
            VideoSlotEffect::Send(reply) => reply,
            _ => unreachable!("an admitted offer always produces a reply"),
        }
    }

    async fn launch(
        &mut self,
        launch: VideoLaunch,
        config: VideoWorkerConfig,
        deadline: Instant,
    ) -> bool {
        let connection = self.connection.clone();
        let slot = Arc::clone(self.slot);
        let worker_launch = launch.clone();
        let (startup, started) = oneshot::channel();
        self.slot
            .install(&launch, async move {
                let preamble = VideoPreamble::new(
                    worker_launch.attempt().session_id(),
                    worker_launch.descriptor(),
                );
                let cancellation = worker_launch.cancellation();
                let worker = async {
                    match config {
                        VideoWorkerConfig::Sender(config) => {
                            run_sender(
                                &connection,
                                preamble,
                                config,
                                deadline,
                                cancellation,
                                startup,
                            )
                            .await
                        }
                        VideoWorkerConfig::Receiver(playback) => {
                            run_receiver(
                                &connection,
                                preamble,
                                playback,
                                deadline,
                                cancellation,
                                startup,
                            )
                            .await
                        }
                    }
                };
                // Keep polling the worker through cancellation so its resources are released
                // before the slot publishes Terminal. The slot owns the join for this task.
                let startup = async {
                    select! {
                        biased;
                        _ = cancellation.cancelled() => false,
                        _ = sleep_until(deadline) => {
                            cancellation.cancel();
                            true
                        }
                        observed = started => {
                            if let Ok(startup) = observed {
                                slot.complete_startup(&worker_launch, startup).await;
                            }
                            false
                        }
                    }
                };
                let (result, expired) = tokio::join!(worker, startup);
                if expired || result.is_err() {
                    VideoTerminalReason::Failed
                } else {
                    VideoTerminalReason::TransportEnded
                }
            })
            .await
    }
}

#[cfg(test)]
mod tests;
