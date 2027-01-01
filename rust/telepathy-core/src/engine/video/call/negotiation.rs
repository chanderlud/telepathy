//! Answers the video controls of the peer.

use super::worker::VideoWorkerConfig;
use super::{CallVideo, VideoAdmission};
use crate::engine::video::platform::PlaybackConfig;
use crate::engine::video::{
    OfferAdmission, VIDEO_NEGOTIATION_TIMEOUT, VideoControl, VideoEnvelope, VideoMediaDescriptor,
    VideoMessage, VideoRejectReason,
};
use crate::types::{VideoSessionId, VideoTerminalReason, VideoUnavailable};
use tokio::select;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until};
#[cfg(target_family = "wasm")]
use wasmtimer::{std::Instant, tokio::sleep_until};

impl CallVideo<'_> {
    /// Handles one video control from the peer and returns the reply to send, if any.
    pub(in crate::engine) async fn receive(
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

    pub(super) async fn finish_admission(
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
}
