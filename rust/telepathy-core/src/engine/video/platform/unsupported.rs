use super::Result;
use super::{CapabilityProbe, PlaybackConfig};
use crate::engine::error::ErrorKind;
use crate::engine::video::{VideoMediaDescriptor, VideoMediaFormat, VideoWorkerStartup};
use crate::types::{
    Capabilities, RecordingConfig, VideoCapabilities, VideoCapabilityAvailability, VideoUnavailable,
};
use bytes::Bytes;
use std::fmt::Display;
use tokio_util::sync::CancellationToken;

pub(crate) async fn probe_capabilities() -> CapabilityProbe {
    CapabilityProbe::new(
        Capabilities::default(),
        VideoCapabilities {
            send: VideoCapabilityAvailability::Unavailable(VideoUnavailable::PlatformUnsupported),
            receive: VideoCapabilityAvailability::Unavailable(
                VideoUnavailable::PlatformUnsupported,
            ),
            send_sources: Vec::new(),
            receive_formats: Vec::new(),
        },
    )
}
pub(crate) fn prepare_sender(
    _: &RecordingConfig,
    _: &Capabilities,
    _: &[VideoMediaFormat],
) -> std::result::Result<VideoMediaDescriptor, VideoUnavailable> {
    Err(VideoUnavailable::PlatformUnsupported)
}
pub(crate) async fn run_sender<S>(
    _: &mut S,
    _: &CancellationToken,
    _: RecordingConfig,
    startup: tokio::sync::oneshot::Sender<VideoWorkerStartup>,
) -> Result<()>
where
    S: futures_util::Sink<Bytes> + Unpin,
    S::Error: Display,
{
    let _ = startup.send(VideoWorkerStartup::Failed);
    Err(ErrorKind::PlatformUnavailable.into())
}
pub(crate) async fn run_receiver<S, E>(
    _: &mut S,
    _: &CancellationToken,
    _: PlaybackConfig,
    startup: tokio::sync::oneshot::Sender<VideoWorkerStartup>,
) -> Result<()>
where
    S: futures_util::Stream<Item = std::result::Result<bytes::BytesMut, E>> + Unpin,
{
    let _ = startup.send(VideoWorkerStartup::Failed);
    Err(ErrorKind::PlatformUnavailable.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::video::platform::{Decoder, Device, Encoder};
    use crate::engine::video::{VideoCodec, VideoSource};

    #[tokio::test]
    async fn unsupported_adapter_query_and_start_report_typed_unavailable() {
        use crate::engine::video::{VideoMediaDescriptor, VideoWorkerStartup};
        use tokio_util::sync::CancellationToken;
        let probe = probe_capabilities().await;
        assert_eq!(
            probe.prepare_receiver(
                VideoMediaDescriptor::display(VideoCodec::H264, 1920, 1080),
                &crate::types::ScreenshareConfig::default()
            ),
            Err(VideoUnavailable::PlatformUnsupported)
        );
        let (compatibility, capabilities) = (probe.compatibility().clone(), probe.video().clone());
        let config = RecordingConfig {
            encoder: Encoder::H264Nvenc,
            device: Device::X11Grab,
            bitrate: 4_000_000,
            framerate: 60,
            height: Some(720),
        };

        assert_eq!(
            capabilities.formats(VideoSource::Display),
            Err(VideoUnavailable::PlatformUnsupported)
        );
        assert_eq!(
            prepare_sender(&config, &compatibility, &[]),
            Err(VideoUnavailable::PlatformUnsupported)
        );
        let stop = CancellationToken::new();
        let (startup, event) = tokio::sync::oneshot::channel();
        assert!(
            run_sender(&mut futures_util::sink::drain(), &stop, config, startup)
                .await
                .is_err()
        );
        assert_eq!(event.await.unwrap(), VideoWorkerStartup::Failed);

        let (startup, event) = tokio::sync::oneshot::channel();
        let mut media = futures_util::stream::empty::<std::io::Result<bytes::BytesMut>>();
        assert!(
            run_receiver(
                &mut media,
                &stop,
                PlaybackConfig::new(Decoder::H264, 800, 600),
                startup
            )
            .await
            .is_err()
        );
        assert_eq!(event.await.unwrap(), VideoWorkerStartup::Failed);
    }
}
