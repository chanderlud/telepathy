pub(crate) mod call;
pub(crate) mod platform;
pub(crate) mod transport;

use crate::internal::runtime::spawn_task;
use speedy::{Readable, Writable};
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Duration;
use tokio::sync::{Mutex, mpsc::UnboundedSender};
use tokio_util::sync::CancellationToken;

pub(crate) use crate::types::{
    VideoCodec, VideoLifecycleEvent, VideoMediaFormat, VideoPhase, VideoRole, VideoSessionId,
    VideoSessionIdentity, VideoSource, VideoTerminalReason,
};

/// Revision of the video control body and the media preamble. A peer that cannot read a
/// revision rejects or ends only that video session.
pub(crate) const VIDEO_PROTOCOL_REVISION: u8 = 1;
pub(crate) const VIDEO_CONTROL_MAX_LENGTH: usize = 512;
pub(crate) const VIDEO_PREAMBLE_MAX_LENGTH: usize = 512;
pub(crate) const VIDEO_MEDIA_MAX_FRAME_LENGTH: usize = 64 * 1024;
/// The single startup budget for a session, from offer to first media.
pub(crate) const VIDEO_NEGOTIATION_TIMEOUT: Duration = Duration::from_secs(15);
pub(crate) const MAX_VIDEO_DIMENSION: u32 = 16_384;
/// Lifecycle events that may wait for the frontend before remote offers are refused. A
/// peer decides how often it offers a share.
const MAX_WAITING_EVENTS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoWorkerStartup {
    Ready,
    Failed,
}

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
struct VideoSession {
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
    sessions: Mutex<HashMap<VideoSessionId, VideoSession>>,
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

    async fn stop_where(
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

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoRejectReason {
    UnsupportedSource,
    UnsupportedCodec,
    InvalidDescriptor,
    SessionUnavailable,
    /// The receiver could not read the offer's body revision.
    UnsupportedRevision,
}

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VideoMediaDescriptor {
    source: VideoSource,
    format: VideoMediaFormat,
    width: u32,
    height: u32,
}

impl VideoMediaDescriptor {
    #[cfg_attr(
        not(any(target_os = "windows", target_os = "macos", target_os = "linux")),
        expect(
            dead_code,
            reason = "only used by the desktop ffmpeg backend and tests"
        )
    )]
    pub(crate) const fn display(codec: VideoCodec, width: u32, height: u32) -> Self {
        Self {
            source: VideoSource::Display,
            format: VideoMediaFormat::MpegTs(codec),
            width,
            height,
        }
    }

    pub(crate) const fn source(self) -> VideoSource {
        self.source
    }

    pub(crate) const fn codec(self) -> VideoCodec {
        match self.format {
            VideoMediaFormat::MpegTs(codec) => codec,
        }
    }

    #[cfg(test)]
    pub(crate) const fn dimensions(self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub(crate) const fn is_valid(self) -> bool {
        // A display captured at native size can negotiate before the first frame reveals its dimensions.
        matches!(
            (self.width, self.height),
            (0, 0) | (1..=MAX_VIDEO_DIMENSION, 1..=MAX_VIDEO_DIMENSION)
        )
    }
}

/// The body of one video control, carried inside a [VideoEnvelope].
#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoMessage {
    Offer(VideoMediaDescriptor),
    Ready,
    Reject(VideoRejectReason),
    Stop(VideoTerminalReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VideoControl {
    session_id: VideoSessionId,
    message: VideoMessage,
}

impl VideoControl {
    pub(crate) const fn offer(
        session_id: VideoSessionId,
        descriptor: VideoMediaDescriptor,
    ) -> Self {
        Self {
            session_id,
            message: VideoMessage::Offer(descriptor),
        }
    }

    pub(crate) const fn ready(session_id: VideoSessionId) -> Self {
        Self {
            session_id,
            message: VideoMessage::Ready,
        }
    }

    pub(crate) const fn reject(session_id: VideoSessionId, reason: VideoRejectReason) -> Self {
        Self {
            session_id,
            message: VideoMessage::Reject(reason),
        }
    }

    pub(crate) const fn stop(session_id: VideoSessionId, reason: VideoTerminalReason) -> Self {
        Self {
            session_id,
            message: VideoMessage::Stop(reason),
        }
    }

    pub(crate) const fn session_id(self) -> VideoSessionId {
        self.session_id
    }

    pub(crate) const fn message(self) -> VideoMessage {
        self.message
    }
}

/// The wire frame for video controls. Never change these fields. Evolve [VideoMessage]
/// and bump [VIDEO_PROTOCOL_REVISION] instead, so that a peer that cannot read a body can
/// still reject that offer or end that session without ending the call.
#[derive(Readable, Writable, Clone, PartialEq, Eq)]
pub(crate) struct VideoEnvelope {
    session_id: VideoSessionId,
    revision: u8,
    opens_session: bool,
    body: Vec<u8>,
}

impl fmt::Debug for VideoEnvelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            session_id,
            revision,
            opens_session,
            body,
        } = self;
        f.debug_struct("VideoEnvelope")
            .field("session_id", session_id)
            .field("revision", revision)
            .field("opens_session", opens_session)
            .field("body_bytes", &body.len())
            .finish()
    }
}

impl VideoEnvelope {
    pub(crate) fn seal(control: VideoControl) -> Self {
        Self {
            session_id: control.session_id,
            revision: VIDEO_PROTOCOL_REVISION,
            opens_session: matches!(control.message, VideoMessage::Offer(_)),
            body: control
                .message
                .write_to_vec()
                .expect("video control bodies always encode"),
        }
    }

    pub(crate) fn open(&self) -> Result<VideoControl, UnreadableVideoControl> {
        let unreadable = UnreadableVideoControl {
            session_id: self.session_id,
            opens_session: self.opens_session,
        };
        if self.revision != VIDEO_PROTOCOL_REVISION || self.body.len() > VIDEO_CONTROL_MAX_LENGTH {
            return Err(unreadable);
        }
        match VideoMessage::read_with_length_from_buffer(&self.body) {
            (Ok(message), consumed) if consumed == self.body.len() => Ok(VideoControl {
                session_id: self.session_id,
                message,
            }),
            _ => Err(unreadable),
        }
    }
}

/// A control this build cannot read, scoped to the session it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UnreadableVideoControl {
    session_id: VideoSessionId,
    opens_session: bool,
}

impl UnreadableVideoControl {
    pub(crate) const fn session_id(self) -> VideoSessionId {
        self.session_id
    }

    pub(crate) const fn opens_session(self) -> bool {
        self.opens_session
    }
}

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VideoPreamble {
    revision: u8,
    session_id: VideoSessionId,
    descriptor: VideoMediaDescriptor,
}

impl VideoPreamble {
    pub(crate) const fn new(session_id: VideoSessionId, descriptor: VideoMediaDescriptor) -> Self {
        Self {
            revision: VIDEO_PROTOCOL_REVISION,
            session_id,
            descriptor,
        }
    }

    pub(crate) const fn session_id(self) -> VideoSessionId {
        self.session_id
    }

    const fn validate(self) -> Result<(), VideoProtocolError> {
        if self.revision != VIDEO_PROTOCOL_REVISION {
            return Err(VideoProtocolError::UnsupportedRevision(self.revision));
        }
        if !self.descriptor.is_valid() {
            return Err(VideoProtocolError::InvalidDimensions);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoProtocolError {
    FrameTooLarge,
    Malformed,
    UnsupportedRevision(u8),
    InvalidDimensions,
}

pub(crate) fn encode_preamble(preamble: &VideoPreamble) -> Result<Vec<u8>, VideoProtocolError> {
    preamble.validate()?;
    let encoded = preamble
        .write_to_vec()
        .map_err(|_| VideoProtocolError::Malformed)?;
    if encoded.len() > VIDEO_PREAMBLE_MAX_LENGTH {
        return Err(VideoProtocolError::FrameTooLarge);
    }
    Ok(encoded)
}

pub(crate) fn decode_preamble(bytes: &[u8]) -> Result<VideoPreamble, VideoProtocolError> {
    if bytes.len() > VIDEO_PREAMBLE_MAX_LENGTH {
        return Err(VideoProtocolError::FrameTooLarge);
    }
    let preamble =
        VideoPreamble::read_from_buffer(bytes).map_err(|_| VideoProtocolError::Malformed)?;
    preamble.validate()?;
    Ok(preamble)
}

#[cfg(test)]
mod tests;
