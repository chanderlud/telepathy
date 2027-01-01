use super::{PlaybackConfig, selected};
use crate::engine::video::{VideoMediaDescriptor, VideoMediaFormat};
use crate::types::{
    Capabilities, ScreenshareConfig, VideoCapabilities, VideoCapabilityAvailability,
    VideoUnavailable,
};

pub(crate) struct CapabilityProbe {
    compatibility: Capabilities,
    video: VideoCapabilities,
}

impl CapabilityProbe {
    pub(crate) const fn new(compatibility: Capabilities, video: VideoCapabilities) -> Self {
        Self {
            compatibility,
            video,
        }
    }

    pub(crate) fn prepare_receiver(
        &self,
        descriptor: VideoMediaDescriptor,
        local: &ScreenshareConfig,
    ) -> std::result::Result<PlaybackConfig, VideoUnavailable> {
        if let VideoCapabilityAvailability::Unavailable(reason) = self.video.receive {
            return Err(reason);
        }
        let codec = descriptor.codec();
        self.compatibility
            ._decoders
            .iter()
            .copied()
            .filter(|decoder| decoder.codec() == codec)
            .min_by_key(|decoder| decoder.preference())
            .map(|decoder| PlaybackConfig::new(decoder, local.width, local.height))
            .ok_or(VideoUnavailable::FormatUnavailable(
                VideoMediaFormat::MpegTs(codec),
            ))
    }

    pub(crate) fn compatibility(&self) -> &Capabilities {
        &self.compatibility
    }

    pub(crate) fn video(&self) -> &VideoCapabilities {
        &self.video
    }

    /// False when FFmpeg could not be found or run, so the next query probes again.
    pub(crate) fn found_runtime(&self) -> bool {
        let unavailable =
            VideoCapabilityAvailability::Unavailable(VideoUnavailable::RuntimeUnavailable);
        self.video.send != unavailable || self.video.receive != unavailable
    }
}

/// Holds the latest capability probe, so that starting or answering a share never waits
/// on FFmpeg. A probe that found no FFmpeg is not kept, so installing it takes effect on
/// the next query.
#[derive(Default)]
pub(crate) struct CapabilityCache {
    latest: std::sync::Mutex<Option<std::sync::Arc<CapabilityProbe>>>,
    /// Held by the one probe that may run at a time.
    probing: tokio::sync::Mutex<()>,
}

impl CapabilityCache {
    pub(crate) async fn current(&self) -> std::sync::Arc<CapabilityProbe> {
        self.current_with(selected::probe_capabilities).await
    }

    pub(crate) async fn refresh(&self) -> std::sync::Arc<CapabilityProbe> {
        self.refresh_with(selected::probe_capabilities).await
    }

    pub(super) async fn current_with<F, Fut>(&self, probe: F) -> std::sync::Arc<CapabilityProbe>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = CapabilityProbe>,
    {
        if let Some(found) = self.found_runtime() {
            return found;
        }
        let _probing = self.probing.lock().await;
        // Another query can have probed while this one waited.
        if let Some(found) = self.found_runtime() {
            return found;
        }
        self.store(probe().await)
    }

    pub(super) async fn refresh_with<F, Fut>(&self, probe: F) -> std::sync::Arc<CapabilityProbe>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = CapabilityProbe>,
    {
        let _probing = self.probing.lock().await;
        self.store(probe().await)
    }

    fn found_runtime(&self) -> Option<std::sync::Arc<CapabilityProbe>> {
        self.latest().clone().filter(|probe| probe.found_runtime())
    }

    fn store(&self, probe: CapabilityProbe) -> std::sync::Arc<CapabilityProbe> {
        let probe = std::sync::Arc::new(probe);
        *self.latest() = Some(std::sync::Arc::clone(&probe));
        probe
    }

    fn latest(&self) -> std::sync::MutexGuard<'_, Option<std::sync::Arc<CapabilityProbe>>> {
        self.latest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}
