mod lifecycle_events;
mod offers;
mod stop;
mod worker;

use super::{
    VideoLifecycleEvent, VideoMediaDescriptor, VideoPhase, VideoRole, VideoSessionId,
    VideoSessionIdentity, VideoSource, VideoTerminalReason,
};
pub(in crate::engine) use lifecycle_events::session_video;
#[cfg(all(test, target_os = "linux"))]
pub(super) use offers::MAX_WAITING_EVENTS;
pub(crate) use offers::OfferAdmission;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use tokio::sync::{Mutex, mpsc::UnboundedSender};
use tokio_util::sync::CancellationToken;
pub(crate) use worker::VideoWorkerStartup;

#[derive(Debug)]
enum SessionPhase {
    /// A local offer waits for the peer. No worker exists yet.
    Offering,
    /// Admitted; its worker is about to be installed.
    Starting,
    /// The worker runs but has not moved media yet.
    Installed,
    Active,
    /// Cancelled. The session keeps its place until the worker has joined.
    Stopping {
        terminal: VideoLifecycleEvent,
        joined: CancellationToken,
    },
}

#[derive(Debug)]
pub(super) struct VideoSession {
    role: VideoRole,
    descriptor: VideoMediaDescriptor,
    phase: SessionPhase,
    cancellation: CancellationToken,
}

impl VideoSession {
    fn is_stopping(&self) -> bool {
        matches!(self.phase, SessionPhase::Stopping { .. })
    }
}

/// Everything a worker needs to run one session.
#[derive(Debug, Clone)]
pub(crate) struct VideoLaunch {
    session_id: VideoSessionId,
    descriptor: VideoMediaDescriptor,
    cancellation: CancellationToken,
}

impl VideoLaunch {
    pub(crate) const fn session_id(&self) -> VideoSessionId {
        self.session_id
    }

    pub(crate) const fn descriptor(&self) -> VideoMediaDescriptor {
        self.descriptor
    }

    pub(crate) const fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }
}

/// The video sessions shared with one peer, at most one per role and source. A session
/// keeps its place until its worker has joined, and reports exactly one terminal event.
#[derive(Debug)]
pub(crate) struct VideoSessions {
    peer_id: String,
    events: UnboundedSender<VideoLifecycleEvent>,
    /// The events that wait for the frontend. The sessions before and after this one count
    /// too, because a peer can replace its session at any time. Whoever receives an event
    /// subtracts it once the frontend has answered.
    waiting_events: Arc<AtomicUsize>,
    pub(super) sessions: Mutex<HashMap<VideoSessionId, VideoSession>>,
}

impl VideoSessions {
    pub(crate) fn new(peer_id: String, events: UnboundedSender<VideoLifecycleEvent>) -> Self {
        Self {
            peer_id,
            events,
            waiting_events: Arc::default(),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    fn event(
        &self,
        session_id: VideoSessionId,
        session: &VideoSession,
        phase: VideoPhase,
        terminal_reason: Option<VideoTerminalReason>,
    ) -> VideoLifecycleEvent {
        VideoLifecycleEvent {
            identity: VideoSessionIdentity {
                peer_id: self.peer_id.clone(),
                session_id,
            },
            role: session.role,
            source: session.descriptor.source(),
            phase,
            terminal_reason,
        }
    }

    fn publish(&self, event: VideoLifecycleEvent) {
        self.waiting_events.fetch_add(1, Relaxed);
        let _ = self.events.send(event);
    }

    fn occupied(
        sessions: &HashMap<VideoSessionId, VideoSession>,
        role: VideoRole,
        source: VideoSource,
    ) -> bool {
        Self::holders(sessions, role, source).next().is_some()
    }

    fn holders(
        sessions: &HashMap<VideoSessionId, VideoSession>,
        role: VideoRole,
        source: VideoSource,
    ) -> impl Iterator<Item = &VideoSession> {
        sessions
            .values()
            .filter(move |session| session.role == role && session.descriptor.source() == source)
    }
}

#[cfg(test)]
mod tests;
