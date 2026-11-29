pub mod platform;
pub mod transport;

use crate::internal::utils::spawn_task;
use speedy::{Readable, Writable};
use std::future::Future;
use std::sync::Arc;
use tokio::sync::{Mutex, mpsc::UnboundedSender};
use tokio_util::sync::CancellationToken;

pub(crate) const VIDEO_PROTOCOL_REVISION: u8 = 1;
pub const VIDEO_CONTROL_MAX_FRAME_LENGTH: usize = 8 * 1024 * 1024;
pub const VIDEO_PREAMBLE_MAX_LENGTH: usize = 512;
pub const VIDEO_MEDIA_MAX_FRAME_LENGTH: usize = 64 * 1024;
pub(crate) const VIDEO_NEGOTIATION_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(15);
const MAX_VIDEO_DIMENSION: u32 = 16_384;

pub(crate) use crate::types::{
    VideoCodec, VideoLifecycleEvent, VideoMediaFormat, VideoPhase, VideoRole, VideoSessionId,
    VideoSessionIdentity, VideoSource, VideoTerminalReason,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct LocalVideoGeneration(u64);

impl LocalVideoGeneration {
    pub(crate) const fn initial() -> Self {
        Self(0)
    }

    pub(crate) const fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoWorkerStartup {
    Ready,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoAttempt {
    session_id: VideoSessionId,
    generation: LocalVideoGeneration,
}

impl VideoAttempt {
    pub(crate) const fn new(session_id: VideoSessionId, generation: LocalVideoGeneration) -> Self {
        Self {
            session_id,
            generation,
        }
    }

    pub(crate) fn accepts(self, control: VideoControl) -> bool {
        self.session_id == control.session_id()
    }

    pub const fn session_id(self) -> VideoSessionId {
        self.session_id
    }
}

#[derive(Debug)]
enum ReservationPhase {
    WaitingReady,
    Starting,
    WorkerInstalled,
    Active,
    Stopping {
        terminal: VideoLifecycleEvent,
        joined: CancellationToken,
    },
}

#[derive(Debug)]
struct VideoReservation {
    attempt: VideoAttempt,
    role: VideoRole,
    phase: ReservationPhase,
    descriptor: VideoMediaDescriptor,
    cancellation: CancellationToken,
}

impl VideoReservation {
    fn event(
        &self,
        peer_id: &str,
        phase: VideoPhase,
        terminal_reason: Option<VideoTerminalReason>,
    ) -> VideoLifecycleEvent {
        VideoLifecycleEvent {
            identity: VideoSessionIdentity {
                peer_id: peer_id.to_owned(),
                session_id: self.attempt.session_id(),
            },
            role: self.role,
            source: self.descriptor.source(),
            phase,
            terminal_reason,
        }
    }

    fn launch(&self) -> VideoLaunch {
        VideoLaunch {
            attempt: self.attempt,
            role: self.role,
            descriptor: self.descriptor,
            cancellation: self.cancellation.clone(),
        }
    }
}

#[derive(Debug)]
struct VideoSlotState {
    generation: LocalVideoGeneration,
    reservation: Option<VideoReservation>,
}

impl VideoSlotState {
    fn offer_reply(&self, offer: VideoOffer, local_offer_wins: bool) -> Option<VideoControl> {
        if VideoControl::Offer(offer).validate().is_err() {
            return Some(VideoControl::reject(
                offer.session_id,
                VideoRejectReason::InvalidDescriptor,
            ));
        }
        let current = self.reservation.as_ref()?;
        let same_session = current.attempt.session_id() == offer.session_id;
        if same_session
            && current.role == VideoRole::Receiver
            && current.descriptor == offer.descriptor
            && !matches!(current.phase, ReservationPhase::Stopping { .. })
        {
            return Some(VideoControl::ready(offer.session_id));
        }
        if !same_session
            && matches!(current.phase, ReservationPhase::WaitingReady)
            && !local_offer_wins
        {
            return None;
        }
        Some(VideoControl::reject(
            offer.session_id,
            VideoRejectReason::SessionUnavailable,
        ))
    }
}

#[derive(Debug)]
pub struct VideoSlot {
    peer_id: String,
    events: UnboundedSender<VideoLifecycleEvent>,
    state: Mutex<VideoSlotState>,
}

#[derive(Debug, Clone)]
pub struct VideoLaunch {
    attempt: VideoAttempt,
    role: VideoRole,
    descriptor: VideoMediaDescriptor,
    cancellation: CancellationToken,
}

impl VideoLaunch {
    pub const fn attempt(&self) -> VideoAttempt {
        self.attempt
    }

    pub const fn role(&self) -> VideoRole {
        self.role
    }

    pub const fn descriptor(&self) -> VideoMediaDescriptor {
        self.descriptor
    }

    pub const fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }
}

#[derive(Debug)]
pub enum VideoSlotEffect {
    Ignored,
    Send(VideoControl),
    Launch(VideoLaunch),
    SendAndLaunch(VideoControl, VideoLaunch),
    Terminal(VideoLifecycleEvent),
}

impl VideoSlotEffect {
    #[cfg(test)]
    fn launch(self) -> Option<VideoLaunch> {
        match self {
            Self::Launch(launch) | Self::SendAndLaunch(_, launch) => Some(launch),
            Self::Ignored | Self::Send(_) | Self::Terminal(_) => None,
        }
    }
}

impl VideoSlot {
    pub fn new(peer_id: String, events: UnboundedSender<VideoLifecycleEvent>) -> Self {
        Self {
            peer_id,
            events,
            state: Mutex::new(VideoSlotState {
                generation: LocalVideoGeneration::initial(),
                reservation: None,
            }),
        }
    }

    pub async fn start_local(
        &self,
        descriptor: VideoMediaDescriptor,
    ) -> Option<(VideoAttempt, VideoControl)> {
        let mut state = self.state.lock().await;
        if state.reservation.is_some() || !descriptor.is_valid() {
            return None;
        }
        let session_id = VideoSessionId::new();
        let reservation = self.reserve(&mut state, session_id, VideoRole::Sender, descriptor);
        Some((
            reservation.attempt,
            VideoControl::offer(session_id, descriptor),
        ))
    }

    pub(crate) async fn offer_reply(
        &self,
        offer: VideoOffer,
        local_offer_wins: bool,
    ) -> Option<VideoControl> {
        self.state.lock().await.offer_reply(offer, local_offer_wins)
    }

    pub async fn receive(&self, control: VideoControl, local_offer_wins: bool) -> VideoSlotEffect {
        match control {
            VideoControl::Offer(offer) => {
                let mut state = self.state.lock().await;
                if let Some(reply) = state.offer_reply(offer, local_offer_wins) {
                    return VideoSlotEffect::Send(reply);
                }
                if let Some(current) = state.reservation.as_ref() {
                    // WaitingReady owns no worker. Displacement completes before admitting the receiver.
                    current.cancellation.cancel();
                    let _ = self.events.send(current.event(
                        &self.peer_id,
                        VideoPhase::Terminal,
                        Some(VideoTerminalReason::Rejected),
                    ));
                }
                let reservation = self.reserve(
                    &mut state,
                    offer.session_id,
                    VideoRole::Receiver,
                    offer.descriptor,
                );
                VideoSlotEffect::SendAndLaunch(
                    VideoControl::ready(offer.session_id),
                    reservation.launch(),
                )
            }
            VideoControl::Ready { .. } => {
                let mut state = self.state.lock().await;
                let Some(current) = state.reservation.as_mut().filter(|current| {
                    current.attempt.accepts(control)
                        && matches!(current.phase, ReservationPhase::WaitingReady)
                }) else {
                    return VideoSlotEffect::Ignored;
                };
                current.phase = ReservationPhase::Starting;
                let _ = self
                    .events
                    .send(current.event(&self.peer_id, VideoPhase::Starting, None));
                VideoSlotEffect::Launch(current.launch())
            }
            VideoControl::Reject { session_id, .. } => self
                .stop_matching(
                    |current| {
                        current.attempt.session_id() == session_id
                            && matches!(current.phase, ReservationPhase::WaitingReady)
                    },
                    VideoTerminalReason::Rejected,
                )
                .await
                .map_or(VideoSlotEffect::Ignored, VideoSlotEffect::Terminal),
            VideoControl::Stop {
                session_id, reason, ..
            } => self
                .stop_session(session_id, reason)
                .await
                .map_or(VideoSlotEffect::Ignored, VideoSlotEffect::Terminal),
        }
    }

    fn reserve<'a>(
        &self,
        state: &'a mut VideoSlotState,
        session_id: VideoSessionId,
        role: VideoRole,
        descriptor: VideoMediaDescriptor,
    ) -> &'a VideoReservation {
        state.generation = state.generation.next();
        let (phase, event_phase) = match role {
            VideoRole::Sender => (ReservationPhase::WaitingReady, VideoPhase::Offering),
            VideoRole::Receiver => (ReservationPhase::Starting, VideoPhase::Starting),
        };
        let reservation = state.reservation.insert(VideoReservation {
            attempt: VideoAttempt::new(session_id, state.generation),
            role,
            phase,
            descriptor,
            cancellation: CancellationToken::new(),
        });
        let _ = self
            .events
            .send(reservation.event(&self.peer_id, event_phase, None));
        reservation
    }

    pub async fn receive_offer(
        &self,
        offer: VideoOffer,
        local_offer_wins: bool,
        receive_formats: &[VideoMediaFormat],
    ) -> VideoSlotEffect {
        if !receive_formats.contains(&offer.descriptor.format) {
            return VideoSlotEffect::Send(VideoControl::reject(
                offer.session_id,
                VideoRejectReason::UnsupportedCodec,
            ));
        }
        self.receive(VideoControl::Offer(offer), local_offer_wins)
            .await
    }

    pub async fn install(
        self: &Arc<Self>,
        launch: &VideoLaunch,
        worker: impl Future<Output = VideoTerminalReason> + Send + 'static,
    ) -> bool {
        let mut state = self.state.lock().await;
        let Some(current) = state.reservation.as_mut().filter(|current| {
            current.attempt == launch.attempt && matches!(current.phase, ReservationPhase::Starting)
        }) else {
            return false;
        };
        current.phase = ReservationPhase::WorkerInstalled;
        let slot = Arc::clone(self);
        let attempt = launch.attempt;
        // Register a supervisor while holding the lock. It owns the join even if every waiter leaves.
        spawn_task(async move {
            let reason = spawn_task(worker)
                .await
                .unwrap_or(VideoTerminalReason::Failed);
            slot.worker_joined(attempt, reason).await;
        });
        true
    }

    pub(crate) async fn active_session(&self) -> Option<VideoLifecycleEvent> {
        let state = self.state.lock().await;
        let current = state.reservation.as_ref()?;
        matches!(current.phase, ReservationPhase::Active)
            .then(|| current.event(&self.peer_id, VideoPhase::Active, None))
    }

    pub async fn complete_startup(
        &self,
        launch: &VideoLaunch,
        startup: VideoWorkerStartup,
    ) -> Option<VideoLifecycleEvent> {
        if startup != VideoWorkerStartup::Ready {
            return None;
        }
        let mut state = self.state.lock().await;
        let current = state.reservation.as_mut()?;
        if current.attempt != launch.attempt
            || !matches!(current.phase, ReservationPhase::WorkerInstalled)
        {
            return None;
        }
        current.phase = ReservationPhase::Active;
        let event = current.event(&self.peer_id, VideoPhase::Active, None);
        let _ = self.events.send(event.clone());
        Some(event)
    }

    async fn worker_joined(&self, attempt: VideoAttempt, reason: VideoTerminalReason) {
        let mut state = self.state.lock().await;
        let Some(current) = state
            .reservation
            .as_ref()
            .filter(|current| current.attempt == attempt)
        else {
            return;
        };
        match &current.phase {
            ReservationPhase::Stopping { terminal, joined } => {
                let _ = self.events.send(terminal.clone());
                joined.cancel();
            }
            _ => {
                let _ = self.events.send(current.event(
                    &self.peer_id,
                    VideoPhase::Terminal,
                    Some(reason),
                ));
            }
        }
        state.reservation = None;
    }

    pub(crate) async fn cancel_current_and_join(
        &self,
        reason: VideoTerminalReason,
    ) -> Option<VideoLifecycleEvent> {
        self.stop_matching(|_| true, reason).await
    }

    pub(crate) async fn stop_session(
        &self,
        session_id: VideoSessionId,
        reason: VideoTerminalReason,
    ) -> Option<VideoLifecycleEvent> {
        self.stop_matching(|current| current.attempt.session_id() == session_id, reason)
            .await
    }

    pub async fn cancel_and_join(
        &self,
        attempt: VideoAttempt,
        reason: VideoTerminalReason,
    ) -> Option<VideoLifecycleEvent> {
        self.stop_matching(|current| current.attempt == attempt, reason)
            .await
    }

    pub(crate) async fn expire_waiting_ready(
        &self,
        attempt: VideoAttempt,
    ) -> Option<VideoLifecycleEvent> {
        self.stop_matching(
            |current| {
                current.attempt == attempt
                    && matches!(current.phase, ReservationPhase::WaitingReady)
            },
            VideoTerminalReason::Failed,
        )
        .await
    }

    async fn stop_matching(
        &self,
        matches: impl FnOnce(&VideoReservation) -> bool,
        reason: VideoTerminalReason,
    ) -> Option<VideoLifecycleEvent> {
        let (joined, claim) = {
            let mut state = self.state.lock().await;
            let current = state.reservation.as_mut()?;
            if !matches(current) {
                return None;
            }
            if let ReservationPhase::Stopping { joined, .. } = &current.phase {
                (joined.clone(), None)
            } else {
                let terminal = current.event(&self.peer_id, VideoPhase::Terminal, Some(reason));
                current.cancellation.cancel();
                if matches!(
                    current.phase,
                    ReservationPhase::WaitingReady | ReservationPhase::Starting
                ) {
                    let _ = self.events.send(terminal.clone());
                    state.reservation = None;
                    return Some(terminal);
                }
                let joined = CancellationToken::new();
                current.phase = ReservationPhase::Stopping {
                    terminal: terminal.clone(),
                    joined: joined.clone(),
                };
                (joined, Some(terminal))
            }
        };
        joined.cancelled().await;
        claim
    }
}

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoRejectReason {
    UnsupportedSource,
    UnsupportedCodec,
    InvalidDescriptor,
    SessionUnavailable,
}

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoMediaDescriptor {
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
    pub const fn display(codec: VideoCodec, width: u32, height: u32) -> Self {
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

    #[cfg_attr(
        not(any(target_os = "windows", target_os = "macos", target_os = "linux")),
        expect(
            dead_code,
            reason = "only used by the desktop ffmpeg backend and tests"
        )
    )]
    pub(crate) const fn codec(self) -> VideoCodec {
        match self.format {
            VideoMediaFormat::MpegTs(codec) => codec,
        }
    }

    #[cfg_attr(
        not(any(target_os = "windows", target_os = "macos", target_os = "linux")),
        expect(
            dead_code,
            reason = "only used by the desktop ffmpeg backend and tests"
        )
    )]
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

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoOffer {
    revision: u8,
    session_id: VideoSessionId,
    descriptor: VideoMediaDescriptor,
}

impl VideoOffer {
    pub(crate) const fn descriptor(&self) -> VideoMediaDescriptor {
        self.descriptor
    }
}

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoControl {
    Offer(VideoOffer),
    Ready {
        revision: u8,
        session_id: VideoSessionId,
    },
    Reject {
        revision: u8,
        session_id: VideoSessionId,
        reason: VideoRejectReason,
    },
    Stop {
        revision: u8,
        session_id: VideoSessionId,
        reason: VideoTerminalReason,
    },
}

impl VideoControl {
    pub const fn offer(session_id: VideoSessionId, descriptor: VideoMediaDescriptor) -> Self {
        Self::Offer(VideoOffer {
            revision: VIDEO_PROTOCOL_REVISION,
            session_id,
            descriptor,
        })
    }

    pub const fn ready(session_id: VideoSessionId) -> Self {
        Self::Ready {
            revision: VIDEO_PROTOCOL_REVISION,
            session_id,
        }
    }

    pub(crate) const fn reject(session_id: VideoSessionId, reason: VideoRejectReason) -> Self {
        Self::Reject {
            revision: VIDEO_PROTOCOL_REVISION,
            session_id,
            reason,
        }
    }

    pub const fn stop(session_id: VideoSessionId, reason: VideoTerminalReason) -> Self {
        Self::Stop {
            revision: VIDEO_PROTOCOL_REVISION,
            session_id,
            reason,
        }
    }

    pub const fn session_id(self) -> VideoSessionId {
        match self {
            Self::Offer(offer) => offer.session_id,
            Self::Ready { session_id, .. }
            | Self::Reject { session_id, .. }
            | Self::Stop { session_id, .. } => session_id,
        }
    }

    pub(crate) const fn validate(self) -> Result<(), VideoProtocolError> {
        let revision = match self {
            Self::Offer(offer) => {
                if !offer.descriptor.is_valid() {
                    return Err(VideoProtocolError::InvalidDimensions);
                }
                offer.revision
            }
            Self::Ready { revision, .. }
            | Self::Reject { revision, .. }
            | Self::Stop { revision, .. } => revision,
        };
        if revision == VIDEO_PROTOCOL_REVISION {
            Ok(())
        } else {
            Err(VideoProtocolError::UnsupportedRevision(revision))
        }
    }
}

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoPreamble {
    revision: u8,
    session_id: VideoSessionId,
    descriptor: VideoMediaDescriptor,
}

impl VideoPreamble {
    pub const fn new(session_id: VideoSessionId, descriptor: VideoMediaDescriptor) -> Self {
        Self::with_revision(VIDEO_PROTOCOL_REVISION, session_id, descriptor)
    }

    pub(crate) const fn with_revision(
        revision: u8,
        session_id: VideoSessionId,
        descriptor: VideoMediaDescriptor,
    ) -> Self {
        Self {
            revision,
            session_id,
            descriptor,
        }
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
pub enum VideoProtocolError {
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
mod tests {
    use super::{
        LocalVideoGeneration, VideoAttempt, VideoCodec, VideoControl, VideoMediaDescriptor,
        VideoPreamble, VideoProtocolError, VideoSessionId, decode_preamble, encode_preamble,
    };
    use super::{
        VideoLaunch, VideoLifecycleEvent, VideoPhase, VideoSlot, VideoSlotEffect,
        VideoTerminalReason, VideoWorkerStartup,
    };
    use crate::internal::state::SessionState;
    use speedy::Writable;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::{mpsc, oneshot};
    use tokio::time::timeout;

    #[test]
    fn preamble_round_trip_preserves_identity_and_descriptor() {
        let session_id = VideoSessionId::new();
        let descriptor = VideoMediaDescriptor::display(VideoCodec::H264, 1920, 1080);
        let preamble = VideoPreamble::new(session_id, descriptor);

        let encoded = encode_preamble(&preamble).expect("valid preamble encodes");
        let decoded = decode_preamble(&encoded).expect("encoded preamble decodes");

        assert_eq!(decoded, preamble);
    }

    #[test]
    fn preamble_rejects_unknown_revision_and_malformed_dimensions() {
        let session_id = VideoSessionId::new();
        let unsupported_revision = VideoPreamble::with_revision(
            99,
            session_id,
            VideoMediaDescriptor::display(VideoCodec::H264, 1920, 1080),
        );
        let malformed_dimensions = VideoPreamble::new(
            session_id,
            VideoMediaDescriptor::display(VideoCodec::H264, 0, 1080),
        );

        assert_eq!(
            decode_preamble(&unsupported_revision.write_to_vec().expect("encodes")),
            Err(VideoProtocolError::UnsupportedRevision(99))
        );
        assert_eq!(
            decode_preamble(&malformed_dimensions.write_to_vec().expect("encodes")),
            Err(VideoProtocolError::InvalidDimensions)
        );
    }

    #[test]
    fn preamble_rejects_unknown_codec_and_oversize_before_decode() {
        let preamble = VideoPreamble::new(
            VideoSessionId::new(),
            VideoMediaDescriptor::display(VideoCodec::H264, 1920, 1080),
        );
        let mut unknown_codec = encode_preamble(&preamble).expect("encodes");
        unknown_codec[25..29].copy_from_slice(&99_u32.to_le_bytes());

        assert_eq!(
            decode_preamble(&unknown_codec),
            Err(VideoProtocolError::Malformed)
        );
        assert_eq!(
            decode_preamble(&vec![0; super::VIDEO_PREAMBLE_MAX_LENGTH + 1]),
            Err(VideoProtocolError::FrameTooLarge)
        );
    }

    #[test]
    fn controls_preserve_identity_and_distinguish_sessions() {
        let session_id = VideoSessionId::new();
        let offer = VideoControl::offer(
            session_id,
            VideoMediaDescriptor::display(VideoCodec::H264, 1920, 1080),
        );

        assert_eq!(offer.session_id(), session_id);
        assert_ne!(
            offer,
            VideoControl::offer(
                VideoSessionId::new(),
                VideoMediaDescriptor::display(VideoCodec::H264, 1920, 1080)
            )
        );
    }

    #[test]
    fn local_generation_advances() {
        let generation = LocalVideoGeneration::initial();

        assert_ne!(generation, generation.next());
    }

    #[test]
    fn attempt_accepts_duplicate_control_but_not_replaced_identity() {
        let session_id = VideoSessionId::new();
        let generation = LocalVideoGeneration::initial();
        let attempt = VideoAttempt::new(session_id, generation);
        let duplicate = VideoControl::ready(session_id);
        let replacement = VideoControl::ready(VideoSessionId::new());

        assert!(attempt.accepts(duplicate));
        assert!(!attempt.accepts(replacement));
    }

    fn slot() -> (Arc<VideoSlot>, mpsc::UnboundedReceiver<VideoLifecycleEvent>) {
        let (events, observed) = mpsc::unbounded_channel();
        (
            Arc::new(VideoSlot::new("alice-desktop".into(), events)),
            observed,
        )
    }

    async fn ready_sender(slot: &VideoSlot) -> VideoLaunch {
        let descriptor = VideoMediaDescriptor::display(VideoCodec::H264, 1280, 720);
        let (_, offer) = slot.start_local(descriptor).await.expect("first offer");
        slot.receive(VideoControl::ready(offer.session_id()), true)
            .await
            .launch()
            .expect("matching ready starts the sender")
    }

    #[tokio::test]
    async fn cancelling_first_stop_waiter_still_releases_slot_after_worker_exits() {
        let (slot, mut events) = slot();
        let launch = ready_sender(&slot).await;
        let attempt = launch.attempt();
        let (release, released) = oneshot::channel();
        assert!(
            slot.install(&launch, async move {
                released.await.unwrap();
                VideoTerminalReason::TransportEnded
            })
            .await
        );
        assert!(slot.active_session().await.is_none());
        let active = slot
            .complete_startup(&launch, VideoWorkerStartup::Ready)
            .await
            .unwrap();
        assert_eq!(active.identity.session_id, attempt.session_id());
        assert_eq!(slot.active_session().await, Some(active.clone()));
        let stop = tokio::spawn({
            let slot = Arc::clone(&slot);
            async move {
                slot.stop_session(attempt.session_id(), VideoTerminalReason::Stopped)
                    .await
            }
        });
        launch.cancellation().cancelled().await;
        assert!(slot.active_session().await.is_none());
        stop.abort();
        assert!(stop.await.unwrap_err().is_cancelled());
        assert!(slot.start_local(launch.descriptor()).await.is_none());
        release.send(()).unwrap();
        let teardown = timeout(
            Duration::from_secs(2),
            slot.cancel_and_join(attempt, VideoTerminalReason::Teardown),
        )
        .await
        .expect("slot owns cleanup when the first stop waiter disappears");
        assert!(teardown.is_none());
        for phase in [
            VideoPhase::Offering,
            VideoPhase::Starting,
            VideoPhase::Active,
            VideoPhase::Terminal,
        ] {
            let event = events.try_recv().unwrap();
            assert_eq!(event.identity, active.identity);
            assert_eq!(event.phase, phase);
            assert_eq!(
                event.terminal_reason,
                (phase == VideoPhase::Terminal).then_some(VideoTerminalReason::Stopped)
            );
        }
        assert!(events.try_recv().is_err());
        assert!(slot.start_local(launch.descriptor()).await.is_some());
    }

    #[tokio::test]
    async fn display_geometry_is_either_unspecified_or_a_bounded_pair_through_negotiation() {
        let max = super::MAX_VIDEO_DIMENSION;
        for (width, height, valid) in [
            (0, 0, true),
            (1, 1, true),
            (max, max, true),
            (0, 1080, false),
            (1920, 0, false),
            (max + 1, 1080, false),
            (1920, max + 1, false),
        ] {
            let descriptor = VideoMediaDescriptor::display(VideoCodec::H264, width, height);
            let (sender, _) = slot();
            assert_eq!(
                sender.start_local(descriptor).await.is_some(),
                valid,
                "local {width}x{height}"
            );
            let session_id = VideoSessionId::new();
            let control = VideoControl::offer(session_id, descriptor);
            let (receiver, _) = slot();
            let effect = receiver.receive(control, true).await;
            let preamble = VideoPreamble::new(session_id, descriptor);
            let wire_bytes = preamble.write_to_vec().unwrap();
            if valid {
                assert!(matches!(effect, VideoSlotEffect::SendAndLaunch(_, _)));
                assert_eq!(encode_preamble(&preamble).unwrap(), wire_bytes);
                assert_eq!(decode_preamble(&wire_bytes), Ok(preamble));
            } else {
                assert!(matches!(
                    effect,
                    VideoSlotEffect::Send(VideoControl::Reject {
                        reason: super::VideoRejectReason::InvalidDescriptor,
                        ..
                    })
                ));
                assert_eq!(
                    encode_preamble(&preamble),
                    Err(VideoProtocolError::InvalidDimensions)
                );
                assert_eq!(
                    decode_preamble(&wire_bytes),
                    Err(VideoProtocolError::InvalidDimensions)
                );
            }
        }
    }

    #[tokio::test]
    async fn stale_worker_is_never_polled_and_cannot_affect_replacement() {
        let (slot, _events) = slot();
        let launch = ready_sender(&slot).await;
        let terminal = slot
            .cancel_and_join(launch.attempt(), VideoTerminalReason::Stopped)
            .await
            .unwrap();
        let (replacement, _) = slot.start_local(launch.descriptor()).await.unwrap();
        let (started, observed) = oneshot::channel();
        assert!(
            !slot
                .install(&launch, async move {
                    started.send(()).unwrap();
                    VideoTerminalReason::Failed
                })
                .await
        );
        assert!(
            observed.await.is_err(),
            "obsolete worker must be dropped without polling"
        );
        assert!(
            slot.complete_startup(&launch, VideoWorkerStartup::Ready)
                .await
                .is_none()
        );
        assert!(
            slot.stop_session(terminal.identity.session_id, VideoTerminalReason::Stopped)
                .await
                .is_none()
        );
        let event = slot.expire_waiting_ready(replacement).await.unwrap();
        assert_eq!(event.identity.session_id, replacement.session_id());
    }

    #[tokio::test]
    async fn concurrent_terminal_claims_wait_for_one_join_and_emit_once() {
        let (slot, mut events) = slot();
        let launch = ready_sender(&slot).await;
        let attempt = launch.attempt();
        let (release, released) = oneshot::channel();
        assert!(
            slot.install(&launch, async move {
                released.await.unwrap();
                VideoTerminalReason::TransportEnded
            })
            .await
        );
        let first = tokio::spawn({
            let slot = Arc::clone(&slot);
            async move {
                slot.cancel_and_join(attempt, VideoTerminalReason::Stopped)
                    .await
            }
        });
        launch.cancellation().cancelled().await;
        let second = slot.cancel_current_and_join(VideoTerminalReason::Teardown);
        tokio::pin!(second);
        assert!(futures_util::poll!(&mut second).is_pending());
        assert!(!first.is_finished());
        release.send(()).unwrap();
        let terminal = first.await.unwrap().unwrap();
        assert!(second.await.is_none());
        assert_eq!(terminal.terminal_reason, Some(VideoTerminalReason::Stopped));
        assert_eq!(events.try_recv().unwrap().phase, VideoPhase::Offering);
        assert_eq!(events.try_recv().unwrap().phase, VideoPhase::Starting);
        assert_eq!(events.try_recv().unwrap(), terminal);
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn session_teardown_waits_for_installed_video_worker() {
        let (sender, _receiver) = mpsc::channel(1);
        let (events, mut observed) = mpsc::unbounded_channel();
        let state = Arc::new(SessionState::new(
            &sender,
            VideoSlot::new("alice-desktop".into(), events),
        ));
        let launch = ready_sender(&state.video_slot).await;
        let (release, released) = oneshot::channel();
        assert!(
            state
                .video_slot
                .install(&launch, async move {
                    released.await.unwrap();
                    VideoTerminalReason::TransportEnded
                })
                .await
        );
        let active = state
            .video_slot
            .complete_startup(&launch, VideoWorkerStartup::Ready)
            .await
            .expect("installed worker activates");
        let teardown = tokio::spawn({
            let state = Arc::clone(&state);
            async move { state.teardown().await }
        });
        launch.cancellation().cancelled().await;
        assert!(!teardown.is_finished());
        release.send(()).unwrap();
        teardown.await.unwrap();
        assert_eq!(observed.try_recv().unwrap().phase, VideoPhase::Offering);
        assert_eq!(observed.try_recv().unwrap().phase, VideoPhase::Starting);
        assert_eq!(observed.try_recv().unwrap(), active);
        let terminal = observed.try_recv().unwrap();
        assert_eq!(terminal.identity, active.identity);
        assert_eq!(terminal.phase, VideoPhase::Terminal);
        assert_eq!(
            terminal.terminal_reason,
            Some(VideoTerminalReason::Teardown)
        );
        assert!(observed.try_recv().is_err());
    }

    #[tokio::test]
    async fn receiving_stop_claims_the_worker_even_if_the_controller_drops_its_wait() {
        let (slot, mut events) = slot();
        let launch = ready_sender(&slot).await;
        let attempt = launch.attempt();
        let (release, released) = oneshot::channel();
        assert!(
            slot.install(&launch, async move {
                released.await.unwrap();
                VideoTerminalReason::TransportEnded
            })
            .await
        );
        {
            let receive = slot.receive(
                VideoControl::stop(attempt.session_id(), VideoTerminalReason::Stopped),
                true,
            );
            tokio::pin!(receive);
            assert!(
                futures_util::poll!(&mut receive).is_pending(),
                "receiving Stop must claim and join the worker"
            );
        }
        assert!(launch.cancellation().is_cancelled());
        release.send(()).unwrap();
        assert!(
            slot.cancel_current_and_join(VideoTerminalReason::Teardown)
                .await
                .is_none()
        );
        assert_eq!(events.try_recv().unwrap().phase, VideoPhase::Offering);
        assert_eq!(events.try_recv().unwrap().phase, VideoPhase::Starting);
        let terminal = events.try_recv().unwrap();
        assert_eq!(terminal.identity.session_id, attempt.session_id());
        assert_eq!(terminal.terminal_reason, Some(VideoTerminalReason::Stopped));
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn offer_preflight_and_admission_recheck_the_same_reservation() {
        let (slot, mut events) = slot();
        let descriptor = VideoMediaDescriptor::display(VideoCodec::H264, 1280, 720);
        let session_id = VideoSessionId::new();
        let control = VideoControl::offer(session_id, descriptor);
        let VideoControl::Offer(offer) = control else {
            unreachable!()
        };
        assert_eq!(slot.offer_reply(offer, true).await, None);
        let (local, _) = slot.start_local(descriptor).await.unwrap();
        let reject = VideoControl::reject(session_id, super::VideoRejectReason::SessionUnavailable);
        assert_eq!(slot.offer_reply(offer, true).await, Some(reject));
        assert!(
            matches!(slot.receive(control, true).await, VideoSlotEffect::Send(reply) if reply == reject)
        );
        assert!(slot.offer_reply(offer, false).await.is_none());
        let launch = slot.receive(control, false).await.launch().unwrap();
        assert_eq!(
            events.try_recv().unwrap().identity.session_id,
            local.session_id()
        );
        let displaced = events.try_recv().unwrap();
        assert_eq!(displaced.identity.session_id, local.session_id());
        assert_eq!(
            displaced.terminal_reason,
            Some(VideoTerminalReason::Rejected)
        );
        assert_eq!(events.try_recv().unwrap().identity.session_id, session_id);
        assert_eq!(
            slot.offer_reply(offer, false).await,
            Some(VideoControl::ready(session_id))
        );
        assert!(
            matches!(slot.receive(control, false).await, VideoSlotEffect::Send(reply) if reply == VideoControl::ready(session_id))
        );
        assert!(events.try_recv().is_err());
        let (release, released) = oneshot::channel();
        assert!(
            slot.install(&launch, async move {
                released.await.unwrap();
                VideoTerminalReason::TransportEnded
            })
            .await
        );
        let stopping = slot.stop_session(session_id, VideoTerminalReason::Stopped);
        tokio::pin!(stopping);
        assert!(futures_util::poll!(&mut stopping).is_pending());
        assert_eq!(slot.offer_reply(offer, false).await, Some(reject));
        release.send(()).unwrap();
        assert_eq!(stopping.await.unwrap().identity.session_id, session_id);
    }

    #[tokio::test]
    async fn stale_waiting_deadline_never_expires_replacement_or_starting_sender() {
        let (slot, mut events) = slot();
        let descriptor = VideoMediaDescriptor::display(VideoCodec::H264, 1920, 1080);
        let (first, _) = slot.start_local(descriptor).await.unwrap();
        let expired = slot.expire_waiting_ready(first).await.unwrap();
        assert_eq!(expired.identity.session_id, first.session_id());
        assert_eq!(expired.terminal_reason, Some(VideoTerminalReason::Failed));
        let (second, _) = slot.start_local(descriptor).await.unwrap();
        assert!(slot.expire_waiting_ready(first).await.is_none());
        let launch = slot
            .receive(VideoControl::ready(second.session_id()), true)
            .await
            .launch()
            .unwrap();
        assert!(slot.expire_waiting_ready(second).await.is_none());
        assert!(matches!(
            slot.receive(
                VideoControl::reject(
                    second.session_id(),
                    super::VideoRejectReason::SessionUnavailable
                ),
                true
            )
            .await,
            VideoSlotEffect::Ignored
        ));
        assert!(
            slot.install(&launch, async { VideoTerminalReason::Failed })
                .await
        );
        assert_eq!(events.recv().await.unwrap().phase, VideoPhase::Offering);
        assert_eq!(events.recv().await.unwrap(), expired);
        assert_eq!(events.recv().await.unwrap().phase, VideoPhase::Offering);
        assert_eq!(events.recv().await.unwrap().phase, VideoPhase::Starting);
        let ended = timeout(Duration::from_secs(2), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ended.identity.session_id, second.session_id());
        assert_eq!(ended.terminal_reason, Some(VideoTerminalReason::Failed));
        assert!(
            slot.cancel_and_join(second, VideoTerminalReason::Teardown)
                .await
                .is_none()
        );
        assert!(events.try_recv().is_err());
    }
}
