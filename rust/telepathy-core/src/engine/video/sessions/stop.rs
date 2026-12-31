use super::{SessionPhase, VideoSession, VideoSessions};
use crate::engine::video::{VideoLifecycleEvent, VideoPhase, VideoSessionId, VideoTerminalReason};
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

/// A session that was told to stop. Its worker may still be finishing.
pub(crate) struct StoppingSession {
    first: bool,
    joined: Option<CancellationToken>,
}

impl StoppingSession {
    /// Whether this stop ended the session, and not an earlier one.
    pub(crate) const fn is_first(&self) -> bool {
        self.first
    }

    /// Resolves once the worker has joined.
    pub(crate) async fn finished(self) {
        if let Some(joined) = self.joined {
            joined.cancelled().await;
        }
    }
}

enum Claim {
    Removed(VideoLifecycleEvent),
    Joining {
        joined: CancellationToken,
        terminal: Option<VideoLifecycleEvent>,
    },
}

impl VideoSessions {
    /// Stops one session and waits until its worker has joined. Only the first caller
    /// receives the terminal event.
    pub(crate) async fn stop(
        &self,
        session_id: VideoSessionId,
        reason: VideoTerminalReason,
    ) -> Option<VideoLifecycleEvent> {
        self.stop_where(session_id, |_| true, reason).await
    }

    /// Tells one session to stop. The caller decides whether to wait for the worker,
    /// which takes as long as its process takes to exit.
    pub(crate) async fn begin_stop(
        &self,
        session_id: VideoSessionId,
        reason: VideoTerminalReason,
    ) -> Option<StoppingSession> {
        let mut sessions = self.sessions.lock().await;
        Some(match self.claim(&mut sessions, session_id, reason)? {
            Claim::Removed(_) => StoppingSession {
                first: true,
                joined: None,
            },
            Claim::Joining { joined, terminal } => StoppingSession {
                first: terminal.is_some(),
                joined: Some(joined),
            },
        })
    }

    /// Stops every session and waits for all of their workers to join.
    pub(crate) async fn stop_all(&self, reason: VideoTerminalReason) {
        let joins: Vec<CancellationToken> = {
            let mut sessions = self.sessions.lock().await;
            let ids: Vec<VideoSessionId> = sessions.keys().copied().collect();
            ids.into_iter()
                .filter_map(
                    |session_id| match self.claim(&mut sessions, session_id, reason) {
                        Some(Claim::Joining { joined, .. }) => Some(joined),
                        _ => None,
                    },
                )
                .collect()
        };
        for joined in joins {
            joined.cancelled().await;
        }
    }

    pub(super) async fn stop_where(
        &self,
        session_id: VideoSessionId,
        matches: impl FnOnce(&VideoSession) -> bool,
        reason: VideoTerminalReason,
    ) -> Option<VideoLifecycleEvent> {
        let claim = {
            let mut sessions = self.sessions.lock().await;
            if !sessions.get(&session_id).is_some_and(matches) {
                return None;
            }
            self.claim(&mut sessions, session_id, reason)?
        };
        match claim {
            Claim::Removed(terminal) => Some(terminal),
            Claim::Joining { joined, terminal } => {
                joined.cancelled().await;
                terminal
            }
        }
    }

    fn claim(
        &self,
        sessions: &mut HashMap<VideoSessionId, VideoSession>,
        session_id: VideoSessionId,
        reason: VideoTerminalReason,
    ) -> Option<Claim> {
        let session = sessions.get_mut(&session_id)?;
        if let SessionPhase::Stopping { joined, .. } = &session.phase {
            return Some(Claim::Joining {
                joined: joined.clone(),
                terminal: None,
            });
        }
        session.cancellation.cancel();
        let terminal = self.event(session_id, session, VideoPhase::Terminal, Some(reason));
        if matches!(
            session.phase,
            SessionPhase::Offering | SessionPhase::Starting
        ) {
            // No worker was installed, so nothing is left to join.
            sessions.remove(&session_id);
            self.publish(terminal.clone());
            return Some(Claim::Removed(terminal));
        }
        let joined = CancellationToken::new();
        session.phase = SessionPhase::Stopping {
            terminal: terminal.clone(),
            joined: joined.clone(),
        };
        Some(Claim::Joining {
            joined,
            terminal: Some(terminal),
        })
    }
}
