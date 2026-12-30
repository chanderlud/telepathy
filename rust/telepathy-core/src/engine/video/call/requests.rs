//! What the frontend asks of the video of a call.

use crate::engine::call::port::{CallPorts, VideoCommand};
use crate::engine::video::VideoMediaDescriptor;
use crate::types::{
    RecordingConfig, ScreenshareConfig, VideoSessionId, VideoSource, VideoStartOutcome,
    VideoStopOutcome, VideoUnavailable,
};
use iroh::PublicKey;
use tokio::select;
use tokio::sync::mpsc::Sender;
use tokio::sync::oneshot;
use tracing::instrument;

impl CallPorts {
    pub(super) async fn direct_video_commands(
        &self,
        peer: PublicKey,
    ) -> Option<Sender<VideoCommand>> {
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

pub(in crate::engine) async fn prepare_video_start(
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
