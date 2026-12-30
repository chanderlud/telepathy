use super::TelepathyHandle;
use crate::types::{
    Contact, VideoCapabilities, VideoSessionIdentity, VideoSource, VideoStartOutcome,
    VideoStopOutcome,
};
use iroh::PublicKey;
use telepathy_audio::devices::AudioHost;

impl<H> TelepathyHandle<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub async fn request_video_source(
        &self,
        contact: &Contact,
        source: VideoSource,
    ) -> VideoStartOutcome {
        self.call_ports
            .request_video_source(&self.screenshare_config, contact.peer_id, source)
            .await
    }

    pub async fn stop_video_source(&self, identity: VideoSessionIdentity) -> VideoStopOutcome {
        let Ok(peer) = identity.peer_id.parse::<PublicKey>() else {
            return VideoStopOutcome::NotFound;
        };
        self.call_ports
            .stop_video_source(peer, identity.session_id)
            .await
    }

    pub async fn video_capabilities(&self) -> VideoCapabilities {
        self.screenshare_config.video_capabilities().await
    }
}
