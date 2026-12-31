use super::{SessionPhase, VideoLaunch, VideoSession, VideoSessions};
use crate::engine::video::{
    VideoControl, VideoLifecycleEvent, VideoMediaDescriptor, VideoPhase, VideoRole, VideoSessionId,
    VideoSource, VideoTerminalReason,
};
use std::collections::HashMap;
use std::sync::atomic::Ordering::Relaxed;
use tokio_util::sync::CancellationToken;

/// Lifecycle events that may wait for the frontend before remote offers are refused. A
/// peer decides how often it offers a share.
pub(in crate::engine::video) const MAX_WAITING_EVENTS: usize = 64;

/// How the sessions answer a remote offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OfferAdmission {
    /// No session for this role and source is running, so the offer may be prepared.
    Open,
    /// The same offer was already admitted; answer Ready again.
    Duplicate,
    /// Another session holds this role and source, the identity is in use, or the frontend
    /// is too far behind.
    Unavailable,
}

impl VideoSessions {
    fn admission(
        &self,
        sessions: &HashMap<VideoSessionId, VideoSession>,
        session_id: VideoSessionId,
        descriptor: VideoMediaDescriptor,
    ) -> OfferAdmission {
        if let Some(existing) = sessions.get(&session_id) {
            let same_offer = existing.role == VideoRole::Receiver
                && existing.descriptor == descriptor
                && !existing.is_stopping();
            return if same_offer {
                OfferAdmission::Duplicate
            } else {
                OfferAdmission::Unavailable
            };
        }
        if self.waiting_events.load(Relaxed) >= MAX_WAITING_EVENTS {
            return OfferAdmission::Unavailable;
        }
        let mut holders = Self::holders(sessions, VideoRole::Receiver, descriptor.source());
        if holders.all(VideoSession::is_stopping) {
            OfferAdmission::Open
        } else {
            OfferAdmission::Unavailable
        }
    }

    /// Waits while a stopping session still holds the place of a share received from
    /// `source`. A peer can offer the next share before the first one's player has
    /// exited.
    pub(crate) async fn receiver_vacated(&self, source: VideoSource) {
        let stopping = {
            let sessions = self.sessions.lock().await;
            Self::holders(&sessions, VideoRole::Receiver, source).find_map(|session| match &session
                .phase
            {
                SessionPhase::Stopping { joined, .. } => Some(joined.clone()),
                _ => None,
            })
        };
        if let Some(joined) = stopping {
            joined.cancelled().await;
        }
    }

    /// Reserves a local offer. Returns None while this source is already being sent.
    pub(crate) async fn start_local(
        &self,
        descriptor: VideoMediaDescriptor,
    ) -> Option<VideoControl> {
        if !descriptor.is_valid() {
            return None;
        }
        let mut sessions = self.sessions.lock().await;
        if Self::occupied(&sessions, VideoRole::Sender, descriptor.source()) {
            return None;
        }
        let session_id = VideoSessionId::new();
        let session = VideoSession {
            role: VideoRole::Sender,
            descriptor,
            phase: SessionPhase::Offering,
            cancellation: CancellationToken::new(),
        };
        self.publish(self.event(session_id, &session, VideoPhase::Offering, None));
        sessions.insert(session_id, session);
        Some(VideoControl::offer(session_id, descriptor))
    }

    /// Checks a remote offer before the receiver spends time preparing playback.
    pub(crate) async fn offer_admission(
        &self,
        session_id: VideoSessionId,
        descriptor: VideoMediaDescriptor,
    ) -> OfferAdmission {
        self.admission(&*self.sessions.lock().await, session_id, descriptor)
    }

    /// Reserves a prepared remote offer as a receiving session.
    pub(crate) async fn admit(
        &self,
        session_id: VideoSessionId,
        descriptor: VideoMediaDescriptor,
    ) -> Result<VideoLaunch, OfferAdmission> {
        let mut sessions = self.sessions.lock().await;
        match self.admission(&sessions, session_id, descriptor) {
            OfferAdmission::Open => {}
            other => return Err(other),
        }
        if Self::occupied(&sessions, VideoRole::Receiver, descriptor.source()) {
            return Err(OfferAdmission::Unavailable);
        }
        let session = VideoSession {
            role: VideoRole::Receiver,
            descriptor,
            phase: SessionPhase::Starting,
            cancellation: CancellationToken::new(),
        };
        self.publish(self.event(session_id, &session, VideoPhase::Starting, None));
        let launch = VideoLaunch {
            session_id,
            descriptor,
            cancellation: session.cancellation.clone(),
        };
        sessions.insert(session_id, session);
        Ok(launch)
    }

    /// Moves a local offer to Starting when the peer is ready for it.
    pub(crate) async fn ready(&self, session_id: VideoSessionId) -> Option<VideoLaunch> {
        let mut sessions = self.sessions.lock().await;
        let session = sessions.get_mut(&session_id).filter(|session| {
            session.role == VideoRole::Sender && matches!(session.phase, SessionPhase::Offering)
        })?;
        session.phase = SessionPhase::Starting;
        let launch = VideoLaunch {
            session_id,
            descriptor: session.descriptor,
            cancellation: session.cancellation.clone(),
        };
        let event = self.event(session_id, session, VideoPhase::Starting, None);
        self.publish(event);
        Some(launch)
    }

    /// Ends a local offer that the peer declined.
    pub(crate) async fn rejected(&self, session_id: VideoSessionId) -> Option<VideoLifecycleEvent> {
        self.stop_where(
            session_id,
            |session| matches!(session.phase, SessionPhase::Offering),
            VideoTerminalReason::Rejected,
        )
        .await
    }

    /// Ends a local offer the peer never answered.
    pub(crate) async fn expire_offer(
        &self,
        session_id: VideoSessionId,
    ) -> Option<VideoLifecycleEvent> {
        self.stop_where(
            session_id,
            |session| matches!(session.phase, SessionPhase::Offering),
            VideoTerminalReason::Failed,
        )
        .await
    }
}
