use super::CallVideo;
use crate::engine::video::platform::PlaybackConfig;
use crate::engine::video::transport::{InboundStream, run_receiver, run_sender};
use crate::engine::video::{VideoLaunch, VideoPreamble};
use crate::types::{RecordingConfig, VideoTerminalReason};
use std::sync::Arc;
use tokio::select;
use tokio::sync::oneshot;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until};
use tracing::{debug, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::{std::Instant, tokio::sleep_until};

pub(super) enum VideoWorkerConfig {
    Sender(RecordingConfig),
    Receiver(PlaybackConfig, oneshot::Receiver<InboundStream>),
}

impl CallVideo<'_> {
    /// Installs a session worker. The session deadline is the only startup timer: it cancels
    /// the worker if media has not started by then.
    pub(super) async fn launch(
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
