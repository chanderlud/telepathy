#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[path = "desktop_ffmpeg.rs"]
mod selected;
#[cfg(any(
    test,
    not(any(target_os = "windows", target_os = "macos", target_os = "linux"))
))]
mod unsupported;

use crate::internal::error::Error;
use crate::internal::video::{VideoCodec, VideoMediaDescriptor, VideoMediaFormat};
use crate::types::{
    Capabilities, ScreenshareConfig, VideoCapabilities, VideoCapabilityAvailability,
    VideoUnavailable,
};
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use bytes::Bytes;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use futures_util::{SinkExt, StreamExt};
pub(crate) use selected::{prepare_sender, run_receiver, run_sender};
use speedy::{Readable, Writable};
use std::fmt::Display;
use std::str::FromStr;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
use unsupported as selected;

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
const BUFFER_SIZE: usize = 512;

type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug, PartialEq, Eq, Readable, Writable)]
pub(crate) enum Device {
    DirectShow,
    GdiGrab,
    DesktopDuplication,
    AVFoundation(Vec<String>),
    X11Grab,
}

impl Display for Device {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DirectShow => formatter.write_str("DirectShow"),
            Self::GdiGrab => formatter.write_str("GDI Grab"),
            Self::DesktopDuplication => formatter.write_str("Desktop Duplication"),
            Self::AVFoundation(devices) => write!(formatter, "AVFoundation: {devices:?}"),
            Self::X11Grab => formatter.write_str("X11 Grab"),
        }
    }
}

impl FromStr for Device {
    type Err = ();

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value {
            "DirectShow" => Ok(Self::DirectShow),
            "GDI Grab" => Ok(Self::GdiGrab),
            "Desktop Duplication" => Ok(Self::DesktopDuplication),
            "X11 Grab" => Ok(Self::X11Grab),
            _ => Err(()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Readable, Writable)]
pub(crate) enum Encoder {
    Libx264,
    H264Nvenc,
    H264Amf,
    H264Qsv,
    H264Vaapi,
    Libx265,
    HevcNvenc,
    HevcAmf,
    HevcQsv,
    HevcVaapi,
    Av1Nvenc,
    Av1Amf,
    Av1Qsv,
    Av1Vaapi,
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
impl Encoder {
    const fn codec(self) -> VideoCodec {
        match self {
            Self::Libx264 | Self::H264Nvenc | Self::H264Amf | Self::H264Qsv | Self::H264Vaapi => {
                VideoCodec::H264
            }
            Self::Libx265 | Self::HevcNvenc | Self::HevcAmf | Self::HevcQsv | Self::HevcVaapi => {
                VideoCodec::Hevc
            }
            Self::Av1Nvenc | Self::Av1Amf | Self::Av1Qsv | Self::Av1Vaapi => VideoCodec::Av1,
        }
    }
}

impl From<Encoder> for &'static str {
    fn from(encoder: Encoder) -> Self {
        match encoder {
            Encoder::Libx264 => "libx264",
            Encoder::H264Nvenc => "h264_nvenc",
            Encoder::H264Amf => "h264_amf",
            Encoder::H264Qsv => "h264_qsv",
            Encoder::H264Vaapi => "h264_vaapi",
            Encoder::Libx265 => "libx265",
            Encoder::HevcNvenc => "hevc_nvenc",
            Encoder::HevcAmf => "hevc_amf",
            Encoder::HevcQsv => "hevc_qsv",
            Encoder::HevcVaapi => "hevc_vaapi",
            Encoder::Av1Nvenc => "av1_nvenc",
            Encoder::Av1Amf => "av1_amf",
            Encoder::Av1Qsv => "av1_qsv",
            Encoder::Av1Vaapi => "av1_vaapi",
        }
    }
}

impl Display for Encoder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str((*self).into())
    }
}

impl FromStr for Encoder {
    type Err = ();

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value {
            "libx264" => Ok(Self::Libx264),
            "h264_nvenc" => Ok(Self::H264Nvenc),
            "h264_amf" => Ok(Self::H264Amf),
            "h264_qsv" => Ok(Self::H264Qsv),
            "h264_vaapi" => Ok(Self::H264Vaapi),
            "libx265" => Ok(Self::Libx265),
            "hevc_nvenc" => Ok(Self::HevcNvenc),
            "hevc_amf" => Ok(Self::HevcAmf),
            "hevc_qsv" => Ok(Self::HevcQsv),
            "hevc_vaapi" => Ok(Self::HevcVaapi),
            "av1_nvenc" => Ok(Self::Av1Nvenc),
            "av1_amf" => Ok(Self::Av1Amf),
            "av1_qsv" => Ok(Self::Av1Qsv),
            "av1_vaapi" => Ok(Self::Av1Vaapi),
            _ => Err(()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decoder {
    H264,
    H264Cuvid,
    H264Qsv,
    Hevc,
    HevcCuvid,
    HevcQsv,
    Libdav1d,
    Av1Cuvid,
    Av1Qsv,
}

impl Decoder {
    pub(crate) const fn codec(self) -> VideoCodec {
        match self {
            Self::H264 | Self::H264Cuvid | Self::H264Qsv => VideoCodec::H264,
            Self::Hevc | Self::HevcCuvid | Self::HevcQsv => VideoCodec::Hevc,
            Self::Libdav1d | Self::Av1Cuvid | Self::Av1Qsv => VideoCodec::Av1,
        }
    }

    /// Hardware decoders are listed whenever FFmpeg was built with them, so they must be
    /// proven on this machine before use.
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    pub(crate) const fn is_hardware(self) -> bool {
        !matches!(self, Self::H264 | Self::Hevc | Self::Libdav1d)
    }

    /// Lower ranks are preferred: NVIDIA, then Intel Quick Sync, then software.
    const fn preference(self) -> u8 {
        match self {
            Self::H264Cuvid | Self::HevcCuvid | Self::Av1Cuvid => 0,
            Self::H264Qsv | Self::HevcQsv | Self::Av1Qsv => 1,
            Self::H264 | Self::Hevc | Self::Libdav1d => 2,
        }
    }
}

impl From<Decoder> for &'static str {
    fn from(decoder: Decoder) -> Self {
        match decoder {
            Decoder::H264 => "h264",
            Decoder::H264Cuvid => "h264_cuvid",
            Decoder::H264Qsv => "h264_qsv",
            Decoder::Hevc => "hevc",
            Decoder::HevcCuvid => "hevc_cuvid",
            Decoder::HevcQsv => "hevc_qsv",
            Decoder::Libdav1d => "libdav1d",
            Decoder::Av1Cuvid => "av1_cuvid",
            Decoder::Av1Qsv => "av1_qsv",
        }
    }
}

impl FromStr for Decoder {
    type Err = ();

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value {
            "h264" => Ok(Self::H264),
            "h264_cuvid" => Ok(Self::H264Cuvid),
            "h264_qsv" => Ok(Self::H264Qsv),
            "hevc" => Ok(Self::Hevc),
            "hevc_cuvid" => Ok(Self::HevcCuvid),
            "hevc_qsv" => Ok(Self::HevcQsv),
            "libdav1d" => Ok(Self::Libdav1d),
            "av1_cuvid" => Ok(Self::Av1Cuvid),
            "av1_qsv" => Ok(Self::Av1Qsv),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlaybackConfig {
    decoder: Decoder,
    width: u32,
    height: u32,
}

impl PlaybackConfig {
    pub(crate) const fn new(decoder: Decoder, width: u32, height: u32) -> Self {
        Self {
            decoder,
            width,
            height,
        }
    }
}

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

    async fn current_with<F, Fut>(&self, probe: F) -> std::sync::Arc<CapabilityProbe>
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

    async fn refresh_with<F, Fut>(&self, probe: F) -> std::sync::Arc<CapabilityProbe>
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

/// Orders usable decoders by preference, keeping hardware decoders only when `verify` proves
/// they decode on this machine.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) async fn usable_decoders<F, Fut>(listed: Vec<Decoder>, verify: F) -> Vec<Decoder>
where
    F: Fn(Decoder) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let checks = listed.into_iter().map(|decoder| {
        let verified = decoder.is_hardware().then(|| verify(decoder));
        async move {
            match verified {
                Some(verified) => verified.await.then_some(decoder),
                None => Some(decoder),
            }
        }
    });
    let mut usable: Vec<Decoder> = futures_util::future::join_all(checks)
        .await
        .into_iter()
        .flatten()
        .collect();
    usable.sort_by_key(|decoder| decoder.preference());
    usable
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) fn encoder_from_str(value: &str) -> std::result::Result<Encoder, ()> {
    selected::encoder_from_str(value)
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
async fn forward_capture_chunk<R, S>(stdout: &mut R, transport: &mut S) -> std::io::Result<bool>
where
    R: AsyncRead + Unpin,
    S: futures_util::Sink<Bytes> + Unpin,
    S::Error: Display,
{
    let mut frame = [0_u8; BUFFER_SIZE];
    let read = stdout.read(&mut frame).await?;
    if read == 0 {
        return Ok(false);
    }
    transport
        .send(Bytes::copy_from_slice(&frame[..read]))
        .await
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    Ok(true)
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub async fn forward_capture_chunks<R, S>(stdout: &mut R, transport: &mut S) -> std::io::Result<()>
where
    R: AsyncRead + Unpin,
    S: futures_util::Sink<Bytes> + Unpin,
    S::Error: Display,
{
    while forward_capture_chunk(stdout, transport).await? {}
    Ok(())
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
async fn forward_playback_frame<S, W, E>(transport: &mut S, stdin: &mut W) -> std::io::Result<bool>
where
    S: futures_util::Stream<Item = std::result::Result<bytes::BytesMut, E>> + Unpin,
    W: AsyncWrite + Unpin,
    E: Display,
{
    while let Some(message) = transport.next().await {
        let message = message.map_err(|error| std::io::Error::other(error.to_string()))?;
        if !message.is_empty() {
            stdin.write_all(&message).await?;
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub async fn forward_playback_frames<S, W, E>(
    transport: &mut S,
    stdin: &mut W,
) -> std::io::Result<()>
where
    S: futures_util::Stream<Item = std::result::Result<bytes::BytesMut, E>> + Unpin,
    W: AsyncWrite + Unpin,
    E: Display,
{
    while forward_playback_frame(transport, stdin).await? {}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        CapabilityCache, CapabilityProbe, Decoder, Device, Encoder, PlaybackConfig,
        forward_capture_chunks, forward_playback_frames, usable_decoders,
    };
    use crate::internal::video::{VideoCodec, VideoMediaDescriptor, VideoMediaFormat, VideoSource};
    use crate::types::{Capabilities, RecordingConfig};
    use crate::types::{
        VideoCapabilities, VideoCapabilityAvailability, VideoSourceCapability, VideoUnavailable,
    };
    use bytes::BytesMut;
    use futures_util::stream;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll};
    use std::time::Duration;
    use tokio::io::{AsyncWrite, AsyncWriteExt};
    use tokio::time::timeout;
    use tokio_util::codec::{FramedWrite, LengthDelimitedCodec};

    struct PartialWriter(Vec<u8>);

    impl AsyncWrite for PartialWriter {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _context: &mut Context<'_>,
            source: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            let written = source.len().min(2);
            self.0.extend_from_slice(&source[..written]);
            Poll::Ready(Ok(written))
        }

        fn poll_flush(
            self: Pin<&mut Self>,
            _context: &mut Context<'_>,
        ) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(
            self: Pin<&mut Self>,
            _context: &mut Context<'_>,
        ) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    fn probe(send: VideoCapabilityAvailability, decoders: Vec<Decoder>) -> CapabilityProbe {
        let receive = if decoders.is_empty() {
            VideoCapabilityAvailability::Unavailable(VideoUnavailable::RuntimeUnavailable)
        } else {
            VideoCapabilityAvailability::Available
        };
        CapabilityProbe::new(
            Capabilities {
                _decoders: decoders,
                ..Default::default()
            },
            VideoCapabilities {
                send,
                receive,
                send_sources: Vec::new(),
                receive_formats: Vec::new(),
            },
        )
    }

    /// The names are those of FFmpeg, and saved settings and the settings page use them.
    #[test]
    fn encoders_decoders_and_devices_have_their_ffmpeg_names_and_codecs() {
        use VideoCodec::{Av1, H264, Hevc};
        for (name, encoder, codec) in [
            ("libx264", Encoder::Libx264, H264),
            ("h264_nvenc", Encoder::H264Nvenc, H264),
            ("h264_amf", Encoder::H264Amf, H264),
            ("h264_qsv", Encoder::H264Qsv, H264),
            ("h264_vaapi", Encoder::H264Vaapi, H264),
            ("libx265", Encoder::Libx265, Hevc),
            ("hevc_nvenc", Encoder::HevcNvenc, Hevc),
            ("hevc_amf", Encoder::HevcAmf, Hevc),
            ("hevc_qsv", Encoder::HevcQsv, Hevc),
            ("hevc_vaapi", Encoder::HevcVaapi, Hevc),
            ("av1_nvenc", Encoder::Av1Nvenc, Av1),
            ("av1_amf", Encoder::Av1Amf, Av1),
            ("av1_qsv", Encoder::Av1Qsv, Av1),
            ("av1_vaapi", Encoder::Av1Vaapi, Av1),
        ] {
            assert_eq!(super::encoder_from_str(name), Ok(encoder));
            assert_eq!(encoder.to_string(), name);
            assert_eq!(encoder.codec(), codec);
        }
        for (name, decoder, codec, hardware) in [
            ("h264", Decoder::H264, H264, false),
            ("h264_cuvid", Decoder::H264Cuvid, H264, true),
            ("h264_qsv", Decoder::H264Qsv, H264, true),
            ("hevc", Decoder::Hevc, Hevc, false),
            ("hevc_cuvid", Decoder::HevcCuvid, Hevc, true),
            ("hevc_qsv", Decoder::HevcQsv, Hevc, true),
            ("libdav1d", Decoder::Libdav1d, Av1, false),
            ("av1_cuvid", Decoder::Av1Cuvid, Av1, true),
            ("av1_qsv", Decoder::Av1Qsv, Av1, true),
        ] {
            assert_eq!(name.parse(), Ok(decoder));
            assert_eq!(<&str>::from(decoder), name);
            assert_eq!(decoder.codec(), codec);
            assert_eq!(decoder.is_hardware(), hardware);
        }
        for (name, device) in [
            ("DirectShow", Device::DirectShow),
            ("GDI Grab", Device::GdiGrab),
            ("Desktop Duplication", Device::DesktopDuplication),
            ("X11 Grab", Device::X11Grab),
        ] {
            assert_eq!(name.parse(), Ok(device.clone()));
            assert_eq!(device.to_string(), name);
        }
        let camera = Device::AVFoundation(vec!["Capture screen 0".into()]);
        assert_eq!(camera.to_string(), r#"AVFoundation: ["Capture screen 0"]"#);
        assert_eq!("libx266".parse::<Encoder>(), Err(()));
        assert_eq!("vp9".parse::<Decoder>(), Err(()));
        assert_eq!("gdigrab".parse::<Device>(), Err(()));
    }

    #[tokio::test]
    async fn found_runtime_is_probed_once_until_settings_refresh() {
        let cache = CapabilityCache::default();
        let probes = AtomicUsize::new(0);
        let counted = || async {
            probes.fetch_add(1, Ordering::SeqCst);
            probe(VideoCapabilityAvailability::Available, vec![Decoder::H264])
        };

        cache.current_with(counted).await;
        cache.current_with(counted).await;
        assert_eq!(
            probes.load(Ordering::SeqCst),
            1,
            "starts and offers reuse the probe"
        );

        cache.refresh_with(counted).await;
        cache.current_with(counted).await;
        assert_eq!(probes.load(Ordering::SeqCst), 2, "settings probe again");
    }

    /// FFmpeg comes without ffplay in some packages.
    #[test]
    fn one_of_the_two_programs_is_a_found_runtime() {
        use VideoCapabilityAvailability::{Available, Unavailable};
        let missing = || Unavailable(VideoUnavailable::RuntimeUnavailable);
        assert!(probe(Available, Vec::new()).found_runtime());
        assert!(probe(missing(), vec![Decoder::H264]).found_runtime());
        assert!(!probe(missing(), Vec::new()).found_runtime());
    }

    /// MEDIAX-02: settings can probe for many seconds, and a share or an offer has 15
    /// seconds to start.
    #[tokio::test]
    async fn a_running_refresh_does_not_hold_up_queries() {
        let cache = CapabilityCache::default();
        let found =
            |decoder| async move { probe(VideoCapabilityAvailability::Available, vec![decoder]) };
        let before = cache.current_with(|| found(Decoder::H264)).await;
        let release = tokio::sync::Notify::new();
        let refresh = cache.refresh_with(|| async {
            release.notified().await;
            found(Decoder::Hevc).await
        });
        let mut refresh = std::pin::pin!(refresh);
        assert!(futures_util::poll!(&mut refresh).is_pending());

        let during = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            cache.current_with(|| async { unreachable!("the last result answers the query") }),
        )
        .await
        .expect("the query must not wait for the refresh");
        assert!(std::sync::Arc::ptr_eq(&before, &during));

        release.notify_one();
        let refreshed = refresh.await;
        let after = cache.current_with(|| found(Decoder::H264)).await;
        assert!(std::sync::Arc::ptr_eq(&refreshed, &after));
    }

    #[tokio::test]
    async fn missing_runtime_is_probed_again_on_the_next_query() {
        let cache = CapabilityCache::default();
        let missing = || async {
            probe(
                VideoCapabilityAvailability::Unavailable(VideoUnavailable::RuntimeUnavailable),
                Vec::new(),
            )
        };
        assert!(!cache.current_with(missing).await.found_runtime());

        let installed = cache
            .current_with(|| async {
                probe(VideoCapabilityAvailability::Available, vec![Decoder::Hevc])
            })
            .await;

        assert!(
            installed.found_runtime(),
            "installing FFmpeg needs no restart"
        );
    }

    #[tokio::test]
    async fn verified_hardware_decoders_are_preferred_and_unverified_ones_dropped() {
        let listed = vec![
            Decoder::H264,
            Decoder::H264Cuvid,
            Decoder::H264Qsv,
            Decoder::Hevc,
            Decoder::HevcCuvid,
            Decoder::Libdav1d,
            Decoder::Av1Qsv,
        ];
        // This machine has Intel Quick Sync but no NVIDIA decoder.
        let usable = usable_decoders(listed, |decoder| async move {
            matches!(decoder, Decoder::H264Qsv | Decoder::Av1Qsv)
        })
        .await;

        assert_eq!(
            usable,
            [
                Decoder::H264Qsv,
                Decoder::Av1Qsv,
                Decoder::H264,
                Decoder::Hevc,
                Decoder::Libdav1d
            ]
        );
        let probe = probe(VideoCapabilityAvailability::Available, usable);
        let local = crate::types::ScreenshareConfig::default();
        for (codec, expected) in [
            (VideoCodec::H264, Decoder::H264Qsv),
            (VideoCodec::Hevc, Decoder::Hevc),
            (VideoCodec::Av1, Decoder::Av1Qsv),
        ] {
            assert_eq!(
                probe.prepare_receiver(VideoMediaDescriptor::display(codec, 1920, 1080), &local),
                Ok(PlaybackConfig::new(expected, 1280, 720)),
                "{codec:?}"
            );
        }
    }

    #[tokio::test]
    async fn receiver_prefers_hardware_regardless_of_listing_order() {
        let probe = probe(
            VideoCapabilityAvailability::Available,
            vec![Decoder::Hevc, Decoder::HevcQsv, Decoder::HevcCuvid],
        );
        assert_eq!(
            probe.prepare_receiver(
                VideoMediaDescriptor::display(VideoCodec::Hevc, 3840, 2160),
                &crate::types::ScreenshareConfig::default()
            ),
            Ok(PlaybackConfig::new(Decoder::HevcCuvid, 1280, 720))
        );
    }

    #[tokio::test]
    async fn playback_writes_each_frame_completely_and_stops_on_a_reset() {
        let payload = BytesMut::from(&b"complete frame payload"[..]);
        let mut frames = stream::iter([Ok::<_, std::io::Error>(payload.clone())]);
        let mut writer = PartialWriter(Vec::new());
        forward_playback_frames(&mut frames, &mut writer)
            .await
            .unwrap();
        assert_eq!(writer.0, payload);

        let mut reset = stream::iter([Err::<BytesMut, _>(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "media stream reset",
        ))]);
        let mut writer = PartialWriter(Vec::new());
        assert!(
            forward_playback_frames(&mut reset, &mut writer)
                .await
                .is_err()
        );
        assert!(writer.0.is_empty());
    }

    #[tokio::test]
    async fn closed_pipes_fail_capture_and_playback() {
        let (writer, reader) = tokio::io::duplex(128);
        drop(reader);
        let mut transport = FramedWrite::new(writer, LengthDelimitedCodec::new());
        let mut source = &b"captured video"[..];
        assert!(
            forward_capture_chunks(&mut source, &mut transport)
                .await
                .is_err()
        );

        let (mut writer, reader) = tokio::io::duplex(128);
        drop(reader);
        let mut frames = stream::iter([Ok::<_, std::io::Error>(BytesMut::from(&b"encoded"[..]))]);
        assert!(
            forward_playback_frames(&mut frames, &mut writer)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn blocked_capture_stops_promptly_when_cancelled() {
        let (mut source_writer, mut source_reader) = tokio::io::duplex(128);
        let source = tokio::spawn(async move {
            let _ = source_writer.write_all(&vec![9_u8; 64 * 1024]).await;
        });
        let (frame_writer, _held_reader) = tokio::io::duplex(128);
        let mut transport = FramedWrite::new(frame_writer, LengthDelimitedCodec::new());
        let stop = tokio_util::sync::CancellationToken::new();
        let transfer = tokio::spawn({
            let stop = stop.clone();
            async move {
                tokio::select! {
                    _ = forward_capture_chunks(&mut source_reader, &mut transport) => false,
                    _ = stop.cancelled() => true,
                }
            }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            !transfer.is_finished(),
            "capture waits while the receiver is not reading"
        );

        stop.cancel();

        assert!(
            timeout(Duration::from_secs(1), transfer)
                .await
                .unwrap()
                .unwrap()
        );
        timeout(Duration::from_secs(1), source)
            .await
            .unwrap()
            .unwrap();
    }

    #[test]
    fn capabilities_represent_send_only_source_formats_without_boolean_ambiguity() {
        let format = VideoMediaFormat::MpegTs(VideoCodec::H264);
        let capabilities = VideoCapabilities {
            send: VideoCapabilityAvailability::Available,
            receive: VideoCapabilityAvailability::Unavailable(VideoUnavailable::RuntimeUnavailable),
            send_sources: vec![VideoSourceCapability {
                source: VideoSource::Display,
                formats: vec![format],
            }],
            receive_formats: Vec::new(),
        };

        assert_eq!(
            capabilities.formats(VideoSource::Display),
            Ok(&[format][..])
        );
        assert_eq!(
            capabilities.receive,
            VideoCapabilityAvailability::Unavailable(VideoUnavailable::RuntimeUnavailable)
        );
    }

    #[test]
    fn available_empty_capabilities_remain_distinct_from_unavailable() {
        let capabilities = VideoCapabilities {
            send: VideoCapabilityAvailability::Available,
            receive: VideoCapabilityAvailability::Available,
            send_sources: Vec::new(),
            receive_formats: Vec::new(),
        };

        assert_eq!(
            capabilities.formats(VideoSource::Display),
            Err(VideoUnavailable::SourceUnavailable(VideoSource::Display))
        );
        assert_eq!(capabilities.receive, VideoCapabilityAvailability::Available);
    }

    #[tokio::test]
    async fn unsupported_adapter_query_and_start_report_typed_unavailable() {
        use crate::internal::video::{VideoMediaDescriptor, VideoWorkerStartup};
        use tokio_util::sync::CancellationToken;
        let probe = super::unsupported::probe_capabilities().await;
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
            super::unsupported::prepare_sender(&config, &compatibility, &[]),
            Err(VideoUnavailable::PlatformUnsupported)
        );
        let stop = CancellationToken::new();
        let (startup, event) = tokio::sync::oneshot::channel();
        assert!(
            super::unsupported::run_sender(
                &mut futures_util::sink::drain(),
                &stop,
                config,
                startup
            )
            .await
            .is_err()
        );
        assert_eq!(event.await.unwrap(), VideoWorkerStartup::Failed);

        let (startup, event) = tokio::sync::oneshot::channel();
        let mut media = futures_util::stream::empty::<std::io::Result<bytes::BytesMut>>();
        assert!(
            super::unsupported::run_receiver(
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
