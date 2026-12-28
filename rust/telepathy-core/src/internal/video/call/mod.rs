//! Video negotiation and media workers for a single direct call.
use crate::internal::Result;
use crate::internal::call::port::{CallPorts, VideoCommand};
use crate::internal::frontend_events::FrontendEvents;
use crate::internal::messages::ProtocolMessage;
use crate::internal::runtime::spawn_task;
use crate::internal::session::ControlWriter;
use crate::internal::video::platform::PlaybackConfig;
use crate::internal::video::transport::{InboundStream, InboundStreams, run_receiver, run_sender};
use crate::internal::video::{
    OfferAdmission, VIDEO_NEGOTIATION_TIMEOUT, VideoControl, VideoEnvelope, VideoLaunch,
    VideoMediaDescriptor, VideoMessage, VideoPreamble, VideoRejectReason, VideoSessions,
};
use crate::types::{
    RecordingConfig, ScreenshareConfig, VideoSessionId, VideoSessionIdentity, VideoSource,
    VideoStartOutcome, VideoStopOutcome, VideoTerminalReason, VideoUnavailable,
};
use futures_util::future::BoxFuture;
use iroh::{
    PublicKey,
    endpoint::{Connection, RecvStream},
};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until};
use tokio::{
    select,
    sync::{
        mpsc::{Receiver, Sender, UnboundedReceiver, UnboundedSender, unbounded_channel},
        oneshot,
    },
};
use tracing::{debug, instrument, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::{std::Instant, tokio::sleep_until};

impl CallPorts {
    async fn direct_video_commands(&self, peer: PublicKey) -> Option<Sender<VideoCommand>> {
        Some(self.open_port(peer).await?.video())
    }

    #[instrument(name = "video", skip_all)]
    pub(crate) async fn request_video_source(
        &self,
        screenshare_config: &ScreenshareConfig,
        peer: PublicKey,
        source: VideoSource,
    ) -> VideoStartOutcome {
        let Some(commands) = self.direct_video_commands(peer).await else {
            return VideoStartOutcome::NoSession;
        };
        prepare_video_start(commands, screenshare_config.prepare_video_sender(source)).await
    }

    pub(crate) async fn stop_video_source(
        &self,
        peer: PublicKey,
        session_id: VideoSessionId,
    ) -> VideoStopOutcome {
        let Some(commands) = self.direct_video_commands(peer).await else {
            return VideoStopOutcome::NotFound;
        };
        let (result, outcome) = oneshot::channel();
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

enum VideoWorkerConfig {
    Sender(RecordingConfig),
    Receiver(PlaybackConfig, oneshot::Receiver<InboundStream>),
}

pub(in crate::internal) enum VideoAction {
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
pub(in crate::internal) struct CallVideo<'a> {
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
    pub(in crate::internal) fn new(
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
    pub(in crate::internal) fn close_commands(&mut self) {
        self.commands.close();
        while let Ok(command) = self.commands.try_recv() {
            command.settle_closed();
        }
    }

    /// Ends video for a call whose controller has exited, and waits until every worker
    /// has joined.
    pub(in crate::internal) async fn shut_down(mut self) {
        // Dropping the admission drops its preparation future.
        if let Some(admission) = self.admission.take() {
            debug!(
                event = "video_preparation_abandoned_at_call_end",
                video.session = ?admission.session_id
            );
        }
        self.sessions.stop_all(VideoTerminalReason::Teardown).await;
    }

    pub(in crate::internal) async fn next_action(&mut self) -> VideoAction {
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

    pub(in crate::internal) async fn apply(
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

    async fn handle_command(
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

    /// Handles one video control from the peer and returns the reply to send, if any.
    pub(in crate::internal) async fn receive(
        &mut self,
        envelope: &VideoEnvelope,
    ) -> Option<VideoControl> {
        let control = match envelope.open() {
            Ok(control) => control,
            Err(unreadable) => {
                // Only this session is affected; the call and other sessions carry on.
                let session_id = unreadable.session_id();
                self.offers.take_if(|offer| offer.session_id == session_id);
                let preparing = self.abandon_admission(session_id);
                if preparing
                    || self
                        .sessions
                        .begin_stop(session_id, VideoTerminalReason::Failed)
                        .await
                        .is_some_and(|stopping| stopping.is_first())
                {
                    return Some(VideoControl::stop(session_id, VideoTerminalReason::Failed));
                }
                return unreadable.opens_session().then(|| {
                    VideoControl::reject(session_id, VideoRejectReason::UnsupportedRevision)
                });
            }
        };
        let session_id = control.session_id();
        match control.message() {
            VideoMessage::Offer(descriptor) => self.receive_offer(session_id, descriptor).await,
            VideoMessage::Ready => {
                let launch = self.sessions.ready(session_id).await?;
                let Some(offer) = self.offers.take_if(|offer| offer.session_id == session_id)
                else {
                    // Offers and their sessions change together, so this only guards a bug.
                    self.sessions
                        .stop(session_id, VideoTerminalReason::Failed)
                        .await;
                    return Some(VideoControl::stop(session_id, VideoTerminalReason::Failed));
                };
                self.launch(
                    launch,
                    VideoWorkerConfig::Sender(offer.config),
                    offer.deadline,
                )
                .await;
                None
            }
            VideoMessage::Reject(_) => {
                self.offers.take_if(|offer| offer.session_id == session_id);
                self.sessions.rejected(session_id).await;
                None
            }
            VideoMessage::Stop(reason) => {
                self.abandon_admission(session_id);
                self.offers.take_if(|offer| offer.session_id == session_id);
                self.sessions.begin_stop(session_id, reason).await;
                None
            }
        }
    }

    /// Drops the preparation of a remote offer. Returns false if it is for another session.
    fn abandon_admission(&mut self, session_id: VideoSessionId) -> bool {
        self.admission
            .take_if(|admission| admission.session_id == session_id)
            .is_some()
    }

    async fn receive_offer(
        &mut self,
        session_id: VideoSessionId,
        descriptor: VideoMediaDescriptor,
    ) -> Option<VideoControl> {
        if !descriptor.is_valid() {
            return Some(VideoControl::reject(
                session_id,
                VideoRejectReason::InvalidDescriptor,
            ));
        }
        match self.sessions.offer_admission(session_id, descriptor).await {
            OfferAdmission::Duplicate => return Some(VideoControl::ready(session_id)),
            OfferAdmission::Unavailable => {
                return Some(VideoControl::reject(
                    session_id,
                    VideoRejectReason::SessionUnavailable,
                ));
            }
            OfferAdmission::Open => {}
        }
        if let Some(admission) = &self.admission {
            if admission.session_id == session_id && admission.descriptor == descriptor {
                return None;
            }
            // Playback for one offer is prepared at a time; this one gets its own answer.
            return Some(VideoControl::reject(
                session_id,
                VideoRejectReason::SessionUnavailable,
            ));
        }
        let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
        let config = self.config;
        let sessions = self.sessions;
        self.admission = Some(VideoAdmission {
            session_id,
            descriptor,
            deadline,
            prepare: Box::pin(async move {
                select! {
                    biased;
                    _ = sleep_until(deadline) => Err(VideoUnavailable::RuntimeUnavailable),
                    prepared = async {
                        sessions.receiver_vacated(descriptor.source()).await;
                        config.prepare_video_receiver(descriptor).await
                    } => prepared,
                }
            }),
        });
        None
    }

    async fn finish_admission(
        &mut self,
        session_id: VideoSessionId,
        descriptor: VideoMediaDescriptor,
        deadline: Instant,
        prepared: std::result::Result<PlaybackConfig, VideoUnavailable>,
    ) -> VideoControl {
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
                return VideoControl::reject(session_id, reason);
            }
        };
        let launch = match self.sessions.admit(session_id, descriptor).await {
            Ok(launch) => launch,
            Err(OfferAdmission::Duplicate) => return VideoControl::ready(session_id),
            Err(_) => {
                return VideoControl::reject(session_id, VideoRejectReason::SessionUnavailable);
            }
        };
        // Register for the media stream before Ready lets the sender open it.
        let stream = self.streams.expect(session_id);
        if self
            .launch(
                launch,
                VideoWorkerConfig::Receiver(playback, stream),
                deadline,
            )
            .await
        {
            VideoControl::ready(session_id)
        } else {
            VideoControl::reject(session_id, VideoRejectReason::SessionUnavailable)
        }
    }

    /// Installs a session worker. The session deadline is the only startup timer: it cancels
    /// the worker if media has not started by then.
    async fn launch(
        &mut self,
        launch: VideoLaunch,
        config: VideoWorkerConfig,
        deadline: Instant,
    ) -> bool {
        let connection = self.connection.clone();
        let sessions = Arc::clone(self.sessions);
        let ended = self.ended.clone();
        let worker_launch = launch.clone();
        let (startup, started) = oneshot::channel();
        self.sessions
            .install(&launch, async move {
                let session_id = worker_launch.session_id();
                let preamble = VideoPreamble::new(session_id, worker_launch.descriptor());
                let cancellation = worker_launch.cancellation();
                let is_sender = matches!(config, VideoWorkerConfig::Sender(_));
                let worker = async {
                    match config {
                        VideoWorkerConfig::Sender(config) => {
                            run_sender(&connection, preamble, config, cancellation, startup).await
                        }
                        VideoWorkerConfig::Receiver(playback, stream) => {
                            run_receiver(stream, preamble, playback, cancellation, startup).await
                        }
                    }
                };
                // Keep polling the worker through cancellation so its resources are released
                // before the session publishes Terminal.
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
                                sessions.complete_startup(&worker_launch, startup).await;
                            }
                            false
                        }
                    }
                };
                let (result, expired) = tokio::join!(worker, startup);
                match &result {
                    // The user starts these shares, so a peer cannot fill the trace with them.
                    Err(error) if is_sender => {
                        warn!(event = "video_capture_failed", video.session = ?session_id, %error);
                    }
                    Err(error) => {
                        debug!(event = "video_playback_failed", video.session = ?session_id, %error);
                    }
                    Ok(()) => {}
                }
                let reason = match result {
                    _ if expired => VideoTerminalReason::Failed,
                    Ok(()) => VideoTerminalReason::Stopped,
                    Err(_) if connection.close_reason().is_some() => {
                        VideoTerminalReason::TransportEnded
                    }
                    Err(_) => VideoTerminalReason::Failed,
                };
                if expired || !cancellation.is_cancelled() {
                    let _ = ended.send((session_id, reason));
                }
                reason
            })
            .await
    }
}

/// The video sessions of one peer session. A task hands their lifecycle events to the
/// dispatcher one at a time, so a stalled frontend holds one. The last ones of a call can
/// reach it after the call's end.
pub(in crate::internal) fn session_video(
    frontend: &FrontendEvents,
    peer: PublicKey,
) -> VideoSessions {
    let (events, mut video_events) = unbounded_channel();
    let dispatcher = frontend.clone();
    let waiting_events = frontend.waiting_video_events();
    let sessions = VideoSessions {
        waiting_events: Arc::clone(&waiting_events),
        ..VideoSessions::new(peer.to_string(), events)
    };
    spawn_task(async move {
        while let Some(event) = video_events.recv().await {
            dispatcher.video(event).await;
            waiting_events.fetch_sub(1, Relaxed);
        }
    });
    sessions
}

pub(in crate::internal) async fn prepare_video_start(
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
    let (result, outcome) = oneshot::channel();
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

#[cfg(test)]
pub(in crate::internal) mod tests;
