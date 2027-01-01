use super::{SessionPhase, VideoLaunch, VideoSessions};
use crate::engine::runtime::spawn_task;
use crate::engine::video::{VideoLifecycleEvent, VideoPhase, VideoSessionId, VideoTerminalReason};
use std::future::Future;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoWorkerStartup {
    Ready,
    Failed,
}

impl VideoSessions {
    /// Installs the worker for a starting session. Returns false if the session was stopped,
    /// in which case the worker is dropped without being polled.
    pub(crate) async fn install(
        self: &Arc<Self>,
        launch: &VideoLaunch,
        worker: impl Future<Output = VideoTerminalReason> + Send + 'static,
    ) -> bool {
        let mut sessions = self.sessions.lock().await;
        // A stopped session's token is cancelled, so a reused identity can't adopt a stale launch.
        let Some(session) = sessions.get_mut(&launch.session_id).filter(|session| {
            matches!(session.phase, SessionPhase::Starting) && !launch.cancellation.is_cancelled()
        }) else {
            return false;
        };
        session.phase = SessionPhase::Installed;
        let sessions = Arc::clone(self);
        let session_id = launch.session_id;
        // The supervisor owns the join even if every stop waiter goes away.
        spawn_task(async move {
            let reason = spawn_task(worker)
                .await
                .unwrap_or(VideoTerminalReason::Failed);
            sessions.worker_joined(session_id, reason).await;
        });
        true
    }

    /// Publishes Active once the worker has moved its first media.
    pub(crate) async fn complete_startup(
        &self,
        launch: &VideoLaunch,
        startup: VideoWorkerStartup,
    ) -> Option<VideoLifecycleEvent> {
        if startup != VideoWorkerStartup::Ready || launch.cancellation.is_cancelled() {
            return None;
        }
        let mut sessions = self.sessions.lock().await;
        let session = sessions
            .get_mut(&launch.session_id)
            .filter(|session| matches!(session.phase, SessionPhase::Installed))?;
        session.phase = SessionPhase::Active;
        let event = self.event(launch.session_id, session, VideoPhase::Active, None);
        self.publish(event.clone());
        Some(event)
    }

    async fn worker_joined(&self, session_id: VideoSessionId, reason: VideoTerminalReason) {
        let mut sessions = self.sessions.lock().await;
        let Some(session) = sessions.remove(&session_id) else {
            return;
        };
        match session.phase {
            SessionPhase::Stopping { terminal, joined } => {
                self.publish(terminal);
                joined.cancel();
            }
            _ => self.publish(self.event(session_id, &session, VideoPhase::Terminal, Some(reason))),
        }
    }
}
