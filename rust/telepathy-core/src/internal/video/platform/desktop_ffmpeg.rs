// allow: SIZE_OK - target-specific FFmpeg configuration and process adapter must compile together.
use super::{CapabilityProbe, Decoder, Device, Encoder, PlaybackConfig, Result, usable_decoders};
use crate::internal::video::{
    MAX_VIDEO_DIMENSION, VIDEO_NEGOTIATION_TIMEOUT, VideoCodec, VideoMediaDescriptor,
    VideoMediaFormat, VideoSource, VideoWorkerStartup,
};
use crate::types::{
    Capabilities, RecordingConfig, VideoCapabilities, VideoCapabilityAvailability,
    VideoSourceCapability, VideoUnavailable,
};
use bytes::Bytes;
use std::process::{ExitStatus, Stdio};
use std::str::FromStr;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};
use tokio::select;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::{info, instrument};

use crate::internal::error::ErrorKind;

#[cfg(target_os = "windows")]
const CREATION_FLAGS: u32 = 0x08000000;

/// Probes run once per process (and again from settings), so they can afford a cold start.
const LISTING_TIMEOUT: Duration = Duration::from_secs(10);
const DECODE_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

// One 256x256 frame per codec, large enough for every hardware decoder's minimum size.
// Generated with: ffmpeg -f lavfi -i color=c=0x336699:s=256x256:r=25 -frames:v 1 -pix_fmt yuv420p
//   -c:v libx264 -profile:v baseline -f h264 | -c:v libx265 -f hevc | -c:v libaom-av1 -f ivf
const H264_PROBE: &[u8] = include_bytes!("samples/probe.h264");
const HEVC_PROBE: &[u8] = include_bytes!("samples/probe.hevc");
const AV1_PROBE: &[u8] = include_bytes!("samples/probe.ivf");

type Startup = tokio::sync::oneshot::Sender<VideoWorkerStartup>;

impl RecordingConfig {
    fn fixed_input_size(&self) -> bool {
        matches!(self.encoder, Encoder::H264Nvenc | Encoder::H264Qsv)
    }

    fn media_dimensions(&self) -> (u32, u32) {
        if self.fixed_input_size() {
            let height = self.height.unwrap_or(1080);
            // The scale filter rounds the width down to the nearest even pixel.
            let width = u64::from(height) * 1920 / 1080 / 2 * 2;
            (u32::try_from(width).unwrap_or(u32::MAX), height)
        } else {
            (0, 0)
        }
    }

    fn capture_input(&self, command: &mut Command) -> Result<()> {
        match self.device {
            Device::DesktopDuplication => {
                let mut filter = format!("ddagrab=framerate={}", self.framerate);
                if self.fixed_input_size() {
                    filter.push_str(":video_size=1920x1080");
                }
                let hardware_frames = matches!(
                    self.encoder,
                    Encoder::H264Nvenc | Encoder::H264Qsv | Encoder::HevcNvenc | Encoder::Av1Nvenc
                );
                if !hardware_frames || self.height.is_some() {
                    filter.push_str(",hwdownload,format=bgra");
                }
                if let Some(height) = self.height {
                    filter.push_str(&format!(",scale=trunc(oh*a/2)*2:{height}"));
                }
                command.args(["-init_hw_device", "d3d11va", "-filter_complex", &filter]);
            }
            Device::GdiGrab => {
                command.args(["-f", "gdigrab", "-framerate", &self.framerate.to_string()]);
                if self.fixed_input_size() {
                    command.args(["-video_size", "1920x1080"]);
                }
                command.args(["-i", "desktop"]);
                if let Some(height) = self.height {
                    command.args(["-vf", &format!("scale=trunc(oh*a/2)*2:{height}")]);
                }
            }
            _ => return Err(ErrorKind::PlatformUnavailable.into()),
        }
        Ok(())
    }
}

impl RecordingConfig {
    fn make_command(&self, test: bool) -> Result<Command> {
        let mut command = command("ffmpeg");
        self.capture_input(&mut command)?;
        if test {
            command.args(["-frames:v", "1"]);
        }

        command.args([
            "-c:v",
            self.encoder.into(),
            "-delay",
            "0",
            "-b:v",
            self.bitrate.to_string().as_str(),
            "-bufsize",
            "1M",
            "-f",
            "mpegts",
            "-",
        ]);

        Ok(command)
    }

    pub(crate) async fn test_config(&self) -> Result<ExitStatus> {
        let mut command = self.make_command(true)?;
        command.stdout(Stdio::null());

        let mut child = command.spawn()?;
        match timeout(VIDEO_NEGOTIATION_TIMEOUT, child.wait()).await {
            Ok(status) => Ok(status?),
            Err(error) => {
                child.kill().await?;
                Err(error.into())
            }
        }
    }
}

impl PlaybackConfig {
    fn make_command(&self) -> Command {
        let mut command = command("ffplay");
        command.args([
            "-vcodec",
            self.decoder.into(),
            "-f",
            "mpegts",
            "-i",
            "-",
            "-autoexit",
            "-x",
            &self.width.to_string(),
            "-y",
            &self.height.to_string(),
            "-flags",
            "low_delay",
            "-analyzeduration",
            "1",
            "-window_title",
            "Telepathy Screenshare",
        ]);
        command
    }
}

fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    command.creation_flags(CREATION_FLAGS);
    command
}

async fn listing(mut command: Command, deadline: Duration) -> Option<String> {
    command.kill_on_drop(true);
    let output = timeout(deadline, command.output()).await.ok()?.ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn ffmpeg_listing(program: &str, option: &str) -> Option<String> {
    let mut command = command(program);
    command.args(["-hide_banner", option]);
    listing(command, LISTING_TIMEOUT).await
}

/// Proves a decoder works on this machine by decoding one embedded frame.
async fn decodes_probe_frame(decoder: Decoder) -> bool {
    let (sample, demuxer) = match decoder.codec() {
        VideoCodec::H264 => (H264_PROBE, "h264"),
        VideoCodec::Hevc => (HEVC_PROBE, "hevc"),
        VideoCodec::Av1 => (AV1_PROBE, "ivf"),
    };
    let mut command = command("ffmpeg");
    command
        .args(["-hide_banner", "-loglevel", "error", "-c:v"])
        .arg(<&str>::from(decoder))
        .args([
            "-f",
            demuxer,
            "-i",
            "pipe:0",
            "-frames:v",
            "1",
            "-f",
            "null",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null());
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    let decode = async {
        if let Some(mut stdin) = child.stdin.take() {
            // A decoder that fails early closes its input; its exit status reports the failure.
            let _ = stdin.write_all(sample).await;
        }
        child.wait().await
    };
    matches!(timeout(DECODE_PROBE_TIMEOUT, decode).await, Ok(Ok(status)) if status.success())
}

fn video_codecs<T: FromStr>(listing: &str) -> Vec<T> {
    listing
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let flags = fields.next()?;
            if flags.len() != 6 || !flags.starts_with('V') {
                return None;
            }
            fields.next()?.parse().ok()
        })
        .collect()
}

#[cfg(any(target_os = "windows", test))]
fn windows_devices(demuxers: &str, filters: &str) -> Vec<Device> {
    let contains = |listing: &str, name: &str| {
        listing
            .lines()
            .any(|line| line.split_whitespace().nth(1) == Some(name))
    };
    let mut devices = Vec::new();
    if contains(filters, "ddagrab") {
        devices.push(Device::DesktopDuplication);
    }
    if contains(demuxers, "gdigrab") {
        devices.push(Device::GdiGrab);
    }
    devices
}

#[cfg(target_os = "windows")]
async fn capture_devices() -> Option<Vec<Device>> {
    let (demuxers, filters) = tokio::join!(
        ffmpeg_listing("ffmpeg", "-demuxers"),
        ffmpeg_listing("ffmpeg", "-filters")
    );
    let devices = windows_devices(
        demuxers.as_deref().unwrap_or_default(),
        filters.as_deref().unwrap_or_default(),
    );
    if devices.is_empty() && (demuxers.is_none() || filters.is_none()) {
        None
    } else {
        Some(devices)
    }
}

#[cfg(not(target_os = "windows"))]
async fn capture_devices() -> Option<Vec<Device>> {
    Some(Vec::new())
}

pub(crate) async fn probe_capabilities() -> CapabilityProbe {
    let (encoders, decoders, devices) = tokio::join!(
        ffmpeg_listing("ffmpeg", "-encoders"),
        ffmpeg_listing("ffplay", "-decoders"),
        capture_devices(),
    );
    let encoders = encoders.as_deref().map(video_codecs::<Encoder>);
    let decoders = match decoders.as_deref().map(video_codecs::<Decoder>) {
        Some(listed) => Some(usable_decoders(listed, decodes_probe_frame).await),
        None => None,
    };
    let capture_encoders = devices.as_ref().and(encoders.as_deref());
    let devices = devices.unwrap_or_default();
    let video = video_capabilities(capture_encoders, decoders.as_deref(), &devices);
    let compatibility = Capabilities {
        encoders: encoders.unwrap_or_default(),
        _decoders: decoders.unwrap_or_default(),
        devices,
    };
    CapabilityProbe::new(compatibility, video)
}

fn video_capabilities(
    encoders: Option<&[Encoder]>,
    decoders: Option<&[Decoder]>,
    devices: &[Device],
) -> VideoCapabilities {
    let (send, send_sources) = match encoders {
        Some(encoders) => {
            let mut formats = Vec::new();
            for encoder in encoders {
                let format = VideoMediaFormat::MpegTs(encoder.codec());
                if !formats.contains(&format) {
                    formats.push(format);
                }
            }
            let sources = if devices.is_empty() || formats.is_empty() {
                Vec::new()
            } else {
                vec![VideoSourceCapability {
                    source: VideoSource::Display,
                    formats,
                }]
            };
            (VideoCapabilityAvailability::Available, sources)
        }
        None => (
            VideoCapabilityAvailability::Unavailable(VideoUnavailable::RuntimeUnavailable),
            Vec::new(),
        ),
    };
    let (receive, receive_formats) = match decoders {
        Some(decoders) => {
            let mut formats = Vec::new();
            for decoder in decoders {
                let format = VideoMediaFormat::MpegTs(decoder.codec());
                if !formats.contains(&format) {
                    formats.push(format);
                }
            }
            (VideoCapabilityAvailability::Available, formats)
        }
        None => (
            VideoCapabilityAvailability::Unavailable(VideoUnavailable::RuntimeUnavailable),
            Vec::new(),
        ),
    };
    VideoCapabilities {
        send,
        receive,
        send_sources,
        receive_formats,
    }
}

pub(crate) fn encoder_from_str(value: &str) -> std::result::Result<Encoder, ()> {
    Encoder::from_str(value)
}

pub(crate) fn prepare_sender(
    config: &RecordingConfig,
    capabilities: &Capabilities,
    formats: &[VideoMediaFormat],
) -> std::result::Result<VideoMediaDescriptor, VideoUnavailable> {
    if !capabilities.encoders.contains(&config.encoder)
        || !capabilities.devices.contains(&config.device)
        || config
            .height
            .is_some_and(|height| !(1..=MAX_VIDEO_DIMENSION).contains(&height))
    {
        return Err(VideoUnavailable::ConfigurationUnavailable);
    }

    let format = VideoMediaFormat::MpegTs(config.encoder.codec());
    if !formats.contains(&format) {
        return Err(VideoUnavailable::FormatUnavailable(format));
    }

    let (width, height) = config.media_dimensions();
    let descriptor = VideoMediaDescriptor::display(config.encoder.codec(), width, height);
    if !descriptor.is_valid() {
        return Err(VideoUnavailable::ConfigurationUnavailable);
    }
    Ok(descriptor)
}

fn report_startup(startup: &mut Option<Startup>, event: VideoWorkerStartup) {
    if let Some(startup) = startup.take() {
        let _ = startup.send(event);
    }
}

fn exit_result(status: ExitStatus) -> Result<()> {
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("video process exited with {status}")).into())
    }
}

// Drop the media pipe before waiting so a normally finishing child can observe EOF.
async fn finish(child: &mut Child, transfer: Result<()>, cancelled: bool) -> Result<()> {
    if cancelled || transfer.is_err() {
        if let Some(status) = child.try_wait()? {
            if !cancelled {
                exit_result(status)?;
            }
        } else {
            child.kill().await?;
        }
        return transfer;
    }
    match timeout(Duration::from_secs(2), child.wait()).await {
        Ok(status) => exit_result(status?),
        Err(error) => {
            child.kill().await?;
            Err(error.into())
        }
    }
}

fn require_media(ready: bool) -> Result<()> {
    if ready {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "video stream ended before its first media bytes",
        )
        .into())
    }
}

#[instrument(name = "screenshare.record", skip_all)]
pub(crate) async fn run_sender<S>(
    transport: &mut S,
    stop: &CancellationToken,
    config: RecordingConfig,
    startup: Startup,
) -> Result<()>
where
    S: futures_util::Sink<Bytes> + Unpin,
    S::Error: std::fmt::Display,
{
    info!(event = "screenshare_record_start", ?config);
    capture(config.make_command(false), transport, stop, startup).await
}

async fn capture<S>(
    command: Result<Command>,
    transport: &mut S,
    stop: &CancellationToken,
    startup: Startup,
) -> Result<()>
where
    S: futures_util::Sink<Bytes> + Unpin,
    S::Error: std::fmt::Display,
{
    let mut startup = Some(startup);
    let result = async {
        let mut child = command?.stdout(Stdio::piped()).spawn()?;
        let mut stdout = child.stdout.take().ok_or(ErrorKind::PlatformUnavailable)?;
        // The session deadline bounds the wait for first media by cancelling this worker.
        let transfer = select! {
            biased;
            _ = stop.cancelled() => Ok(()),
            result = async {
                if super::forward_capture_chunk(&mut stdout, transport).await? {
                    report_startup(&mut startup, VideoWorkerStartup::Ready);
                    super::forward_capture_chunks(&mut stdout, transport).await?;
                }
                Ok(())
            } => result,
        };
        drop(stdout);
        finish(&mut child, transfer, stop.is_cancelled()).await?;
        require_media(stop.is_cancelled() || startup.is_none())
    }
    .await;
    report_startup(&mut startup, VideoWorkerStartup::Failed);
    result
}

#[instrument(name = "screenshare.playback", skip_all)]
pub(crate) async fn run_receiver<S, E>(
    transport: &mut S,
    stop: &CancellationToken,
    config: PlaybackConfig,
    startup: Startup,
) -> Result<()>
where
    S: futures_util::Stream<Item = std::result::Result<bytes::BytesMut, E>> + Unpin,
    E: std::fmt::Display,
{
    info!("Starting screen playback");
    playback(config.make_command(), transport, stop, startup).await
}

async fn playback<S, E>(
    mut command: Command,
    transport: &mut S,
    stop: &CancellationToken,
    startup: Startup,
) -> Result<()>
where
    S: futures_util::Stream<Item = std::result::Result<bytes::BytesMut, E>> + Unpin,
    E: std::fmt::Display,
{
    let mut startup = Some(startup);
    let result = async {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()?;
        let mut stdin = child.stdin.take().ok_or(ErrorKind::PlatformUnavailable)?;
        let transfer = select! {
            biased;
            _ = stop.cancelled() => Ok(()),
            status = child.wait() => status.map_err(Into::into).and_then(exit_result),
            result = async {
                if super::forward_playback_frame(transport, &mut stdin).await? {
                    report_startup(&mut startup, VideoWorkerStartup::Ready);
                    super::forward_playback_frames(transport, &mut stdin).await?;
                }
                Ok(())
            } => result,
        };
        drop(stdin);
        finish(&mut child, transfer, stop.is_cancelled()).await?;
        require_media(stop.is_cancelled() || startup.is_none())
    }
    .await;
    report_startup(&mut startup, VideoWorkerStartup::Failed);
    result
}

#[cfg(test)]
mod tests {
    use super::{CapabilityProbe, Device, Encoder, prepare_sender};
    use crate::internal::error::{Error, ErrorKind};
    use crate::internal::video::platform::Decoder;
    use crate::internal::video::{VideoCodec, VideoMediaDescriptor};
    use crate::types::{
        Capabilities, RecordingConfig, VideoCapabilityAvailability, VideoUnavailable,
    };

    fn recording_config() -> RecordingConfig {
        RecordingConfig {
            encoder: Encoder::H264Nvenc,
            device: Device::GdiGrab,
            bitrate: 4_000_000,
            framerate: 60,
            height: Some(720),
        }
    }

    fn command_parts(command: &tokio::process::Command) -> (String, Vec<String>) {
        let command = command.as_std();
        (
            command.get_program().to_string_lossy().into_owned(),
            command
                .get_args()
                .map(|argument| argument.to_string_lossy().into_owned())
                .collect(),
        )
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn capture_rejected_by_ffmpeg_fails_before_ready() {
        let config = recording_config();
        let (startup, event) = tokio::sync::oneshot::channel();
        let mut sink = futures_util::sink::drain();
        let result = super::run_sender(
            &mut sink,
            &tokio_util::sync::CancellationToken::new(),
            config,
            startup,
        )
        .await;
        assert_eq!(
            event.await.unwrap(),
            crate::internal::video::VideoWorkerStartup::Failed
        );
        assert!(result.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn capture_forwards_media_and_preserves_late_process_failure() {
        let mut command = super::command("sh");
        command.args(["-c", "printf encoded-media; exit 23"]);
        use futures_util::StreamExt;
        use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};
        let (writer, reader) = tokio::io::duplex(128);
        let mut chunks = FramedWrite::new(writer, LengthDelimitedCodec::new());
        let (startup, event) = tokio::sync::oneshot::channel();
        let result = super::capture(
            Ok(command),
            &mut chunks,
            &tokio_util::sync::CancellationToken::new(),
            startup,
        )
        .await;
        assert_eq!(
            event.await.unwrap(),
            crate::internal::video::VideoWorkerStartup::Ready
        );
        drop(chunks);
        let mut frames = FramedRead::new(reader, LengthDelimitedCodec::new());
        let mut received = Vec::new();
        while let Some(frame) = frames.next().await {
            received.extend_from_slice(&frame.unwrap());
        }
        assert_eq!(&received, b"encoded-media");
        assert!(result.unwrap_err().to_string().contains("23"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_capture_that_ends_by_itself_or_is_stopped_is_no_failure() {
        use crate::internal::video::VideoWorkerStartup::{Failed, Ready};
        let running = tokio_util::sync::CancellationToken::new();
        let stopped = tokio_util::sync::CancellationToken::new();
        stopped.cancel();
        for (stop, reported) in [(running, Ready), (stopped, Failed)] {
            let mut command = super::command("sh");
            command.args(["-c", "printf encoded-media"]);
            let (startup, event) = tokio::sync::oneshot::channel();
            let mut sink = futures_util::sink::drain();

            let result = super::capture(Ok(command), &mut sink, &stop, startup).await;

            assert_eq!(event.await.unwrap(), reported);
            result.unwrap();
        }
    }

    /// The transfer fails because the process has gone, so the process knows the reason.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_failed_process_explains_a_failed_transfer_unless_it_was_stopped() {
        let mut child = super::command("sh")
            .args(["-c", "exit 23"])
            .spawn()
            .unwrap();
        child.wait().await.unwrap();
        let broken_pipe = Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe).into());

        let failed = super::finish(&mut child, broken_pipe, false).await;

        assert!(failed.unwrap_err().to_string().contains("23"));
        super::finish(&mut child, Ok(()), true).await.unwrap();
    }

    /// A process that closes its output but keeps running must not outlive its share.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_capture_that_does_not_exit_after_its_media_is_killed() {
        let pid_file = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let mut command = super::command("sh");
        let script = format!(
            "echo $$ > '{}'; printf encoded-media; exec >&-; exec sleep 600",
            pid_file.display()
        );
        command.args(["-c", &script]);
        let (startup, event) = tokio::sync::oneshot::channel();
        let mut sink = futures_util::sink::drain();

        let result = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            super::capture(Ok(command), &mut sink, &Default::default(), startup),
        )
        .await
        .expect("the wait for the process is bounded");

        assert!(result.is_err());
        assert_eq!(
            event.await.unwrap(),
            crate::internal::video::VideoWorkerStartup::Ready
        );
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        std::fs::remove_file(&pid_file).unwrap();
        assert!(!std::path::Path::new("/proc").join(pid.trim()).exists());
    }

    #[test]
    fn only_video_lines_of_a_listing_name_codecs() {
        let listing = " V....D libx264              libx264 H.264\n \
             VF...D h264_nvenc           NVIDIA NVENC\n \
             A....D libx265              not a video line\n \
             V..... libvpx-vp9           not supported here\n \
             V.... hevc_nvenc            five flags\n \
             V......\n\n V..... av1_qsv\n";
        assert_eq!(
            super::video_codecs::<Encoder>(listing),
            [Encoder::Libx264, Encoder::H264Nvenc, Encoder::Av1Qsv]
        );
    }

    /// Plays `media` through `script` as `ffplay` would be. Returns how playback ended and
    /// what it reported about its start.
    #[cfg(unix)]
    async fn play(
        script: &str,
        media: impl futures_util::Stream<Item = std::io::Result<bytes::BytesMut>> + Unpin,
        stop: &tokio_util::sync::CancellationToken,
    ) -> (
        crate::internal::Result<()>,
        crate::internal::video::VideoWorkerStartup,
    ) {
        let mut command = super::command("sh");
        command.args(["-c", script]);
        let mut media = media;
        let (startup, event) = tokio::sync::oneshot::channel();
        let played = super::playback(command, &mut media, stop, startup).await;
        (played, event.await.unwrap())
    }

    #[cfg(unix)]
    fn encoded_media() -> impl futures_util::Stream<Item = std::io::Result<bytes::BytesMut>> + Unpin
    {
        futures_util::stream::iter([Ok("encoded-".into()), Ok("media".into())])
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn playback_hands_the_player_every_byte_and_waits_for_it() {
        let received = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let script = format!("cat > '{}'", received.display());

        let (played, startup) = play(&script, encoded_media(), &Default::default()).await;

        let bytes = std::fs::read(&received).unwrap();
        std::fs::remove_file(&received).unwrap();
        assert_eq!(bytes, b"encoded-media");
        assert_eq!(startup, crate::internal::video::VideoWorkerStartup::Ready);
        played.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_player_that_exits_before_any_media_fails_the_share() {
        let silent = futures_util::stream::pending();

        let (played, startup) = play("exit 23", silent, &Default::default()).await;

        assert_eq!(startup, crate::internal::video::VideoWorkerStartup::Failed);
        assert!(played.unwrap_err().to_string().contains("23"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn media_that_ends_before_its_first_bytes_fails_the_share() {
        let empty = futures_util::stream::empty();

        let (played, startup) = play("cat > /dev/null", empty, &Default::default()).await;

        assert_eq!(startup, crate::internal::video::VideoWorkerStartup::Failed);
        assert!(played.is_err());
    }

    /// The player stops reading, so the pipe fills up and the next write waits.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn stopping_playback_ends_a_player_that_reads_nothing() {
        use futures_util::StreamExt;
        let pid_file = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let script = format!("echo $$ > '{}'; exec sleep 600", pid_file.display());
        let chunk = || Ok(bytes::BytesMut::zeroed(1024 * 1024));
        let media = futures_util::stream::repeat_with(chunk).boxed();
        let stop = tokio_util::sync::CancellationToken::new();
        let stopping = async {
            while !std::fs::read_to_string(&pid_file).is_ok_and(|pid| pid.ends_with('\n')) {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            stop.cancel();
        };

        let ((played, _), ()) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            tokio::join!(play(&script, media, &stop), stopping)
        })
        .await
        .expect("a full pipe must not hold up the stop");

        let pid = std::fs::read_to_string(&pid_file).unwrap();
        std::fs::remove_file(&pid_file).unwrap();
        played.unwrap();
        assert!(
            !std::path::Path::new("/proc").join(pid.trim()).exists(),
            "the player must be gone, not left as a zombie"
        );
    }

    #[tokio::test]
    async fn embedded_probe_frames_decode_with_software_decoders() {
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_err()
        {
            eprintln!("skipping: ffmpeg is not installed on this host");
            return;
        }
        for decoder in [Decoder::H264, Decoder::Hevc, Decoder::Libdav1d] {
            assert!(super::decodes_probe_frame(decoder).await, "{decoder:?}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn sender_only_becomes_ready_after_transport_accepts_media() {
        let mut command = super::command("sh");
        command.args(["-c", "printf encoded-media"]);
        let (output, input) = tokio::io::duplex(128);
        drop(input);
        let mut transport = tokio_util::codec::FramedWrite::new(
            output,
            tokio_util::codec::LengthDelimitedCodec::new(),
        );
        let (startup, event) = tokio::sync::oneshot::channel();

        let result = super::capture(
            Ok(command),
            &mut transport,
            &tokio_util::sync::CancellationToken::new(),
            startup,
        )
        .await;

        assert_eq!(
            event.await.unwrap(),
            crate::internal::video::VideoWorkerStartup::Failed
        );
        assert!(result.is_err());
    }

    #[test]
    fn gdi_capture_uses_configured_framerate_and_scaled_output() {
        let config = RecordingConfig {
            encoder: Encoder::H264Nvenc,
            device: Device::GdiGrab,
            bitrate: 4_000_000,
            framerate: 60,
            height: Some(720),
        };
        let command = config.make_command(false).unwrap();
        let (program, arguments) = command_parts(&command);

        assert_eq!(program, "ffmpeg");
        assert_eq!(
            arguments,
            [
                "-f",
                "gdigrab",
                "-framerate",
                "60",
                "-video_size",
                "1920x1080",
                "-i",
                "desktop",
                "-vf",
                "scale=trunc(oh*a/2)*2:720",
                "-c:v",
                "h264_nvenc",
                "-delay",
                "0",
                "-b:v",
                "4000000",
                "-bufsize",
                "1M",
                "-f",
                "mpegts",
                "-",
            ]
        );
    }

    #[test]
    fn receiver_command_uses_local_decoder_and_window_size() {
        let descriptor = VideoMediaDescriptor::display(VideoCodec::H264, 1920, 1080);
        let caps = Capabilities {
            _decoders: vec![Decoder::H264Cuvid, Decoder::H264Qsv, Decoder::H264],
            ..Default::default()
        };
        let generic = super::video_capabilities(None, Some(&caps._decoders), &[]);
        let local = crate::types::ScreenshareConfig::from(crate::types::ScreenshareConfigDisk {
            recording_config: None,
            width: 960,
            height: 540,
        });
        let command = CapabilityProbe::new(caps, generic)
            .prepare_receiver(descriptor, &local)
            .unwrap()
            .make_command();
        let (program, arguments) = command_parts(&command);

        assert_eq!(program, "ffplay");
        assert_eq!(
            arguments,
            [
                "-vcodec",
                "h264_cuvid",
                "-f",
                "mpegts",
                "-i",
                "-",
                "-autoexit",
                "-x",
                "960",
                "-y",
                "540",
                "-flags",
                "low_delay",
                "-analyzeduration",
                "1",
                "-window_title",
                "Telepathy Screenshare",
            ]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn failed_and_stalled_listings_never_advertise_codecs() {
        use std::time::Duration;
        use tokio::process::Command;
        let mut failed = Command::new("sh");
        failed.args(["-c", "echo ' V..... libx264 H.264'; exit 1"]);
        assert!(
            super::listing(failed, Duration::from_secs(2))
                .await
                .is_none()
        );

        let mut stalled = Command::new("sleep");
        stalled.arg("60");
        assert!(
            tokio::time::timeout(
                Duration::from_secs(2),
                super::listing(stalled, Duration::from_millis(100))
            )
            .await
            .expect("a stalled listing must be stopped")
            .is_none()
        );
    }

    #[test]
    fn windows_devices_require_the_corresponding_ffmpeg_input_or_filter() {
        let demuxers = " D   gdigrab         GDI screen capture\n D   x11grab         X11";
        let filters = " ... ddagrab           |->V       Grab Desktop via DXGI";

        assert_eq!(
            super::windows_devices(demuxers, filters),
            [Device::DesktopDuplication, Device::GdiGrab]
        );
        assert_eq!(
            super::windows_devices("", filters),
            [Device::DesktopDuplication]
        );
        assert_eq!(super::windows_devices(demuxers, ""), [Device::GdiGrab]);
        assert!(
            super::windows_devices(
                " D   x11grab    replaces gdigrab",
                " ... crop    replacement for ddagrab"
            )
            .is_empty()
        );
    }

    #[test]
    fn native_capture_can_offer_media_before_desktop_size_is_known() {
        let caps = Capabilities {
            encoders: vec![Encoder::Libx264],
            devices: vec![Device::GdiGrab, Device::DesktopDuplication],
            ..Default::default()
        };
        let generic = super::video_capabilities(Some(&caps.encoders), None, &caps.devices);
        let formats = generic.formats(super::VideoSource::Display).unwrap();
        for device in &caps.devices {
            let config = RecordingConfig {
                encoder: Encoder::Libx264,
                device: device.clone(),
                height: None,
                ..recording_config()
            };
            let descriptor = prepare_sender(&config, &caps, formats).expect("native-size offer");
            assert_eq!(descriptor.dimensions(), (0, 0));
            assert!(descriptor.is_valid());
        }
    }

    #[test]
    fn invalid_saved_height_is_rejected_for_native_size_capture() {
        let config = RecordingConfig {
            device: Device::GdiGrab,
            encoder: Encoder::Libx264,
            height: Some(u32::MAX),
            ..recording_config()
        };
        let caps = Capabilities {
            encoders: vec![config.encoder],
            devices: vec![config.device.clone()],
            ..Default::default()
        };
        let formats = [super::VideoMediaFormat::MpegTs(VideoCodec::H264)];
        assert_eq!(
            prepare_sender(&config, &caps, &formats),
            Err(VideoUnavailable::ConfigurationUnavailable)
        );
    }

    /// A scaled capture is as wide as 16:9 makes it, which a height within the limit can
    /// push past it.
    #[test]
    fn a_saved_height_whose_width_does_not_fit_is_rejected() {
        let config = RecordingConfig {
            height: Some(10_000),
            ..recording_config()
        };
        let caps = Capabilities {
            encoders: vec![config.encoder],
            devices: vec![config.device.clone()],
            ..Default::default()
        };
        let formats = [super::VideoMediaFormat::MpegTs(VideoCodec::H264)];
        assert_eq!(
            prepare_sender(&config, &caps, &formats),
            Err(VideoUnavailable::ConfigurationUnavailable)
        );
    }

    #[test]
    fn desktop_duplication_scales_in_its_capture_graph() {
        let mut config = recording_config();
        config.device = Device::DesktopDuplication;
        let command = config.make_command(false).unwrap();
        let (_, args) = command_parts(&command);
        assert!(args.iter().any(|arg| arg == "ddagrab=framerate=60:video_size=1920x1080,hwdownload,format=bgra,scale=trunc(oh*a/2)*2:720"));
        assert!(!args.iter().any(|arg| arg == "-vf"));
        assert_eq!(config.media_dimensions(), (1280, 720));
    }

    /// Only the hardware encoders take the frames from where the GPU keeps them.
    #[test]
    fn desktop_duplication_downloads_frames_for_a_software_encoder() {
        for (encoder, filter) in [
            (
                Encoder::Libx264,
                "ddagrab=framerate=60,hwdownload,format=bgra",
            ),
            (Encoder::HevcNvenc, "ddagrab=framerate=60"),
            (
                Encoder::H264Nvenc,
                "ddagrab=framerate=60:video_size=1920x1080",
            ),
        ] {
            let config = RecordingConfig {
                encoder,
                device: Device::DesktopDuplication,
                height: None,
                ..recording_config()
            };
            let (_, args) = command_parts(&config.make_command(false).unwrap());
            assert!(args.iter().any(|arg| arg == filter), "{args:?}");
        }
    }

    #[test]
    fn unimplemented_device_returns_typed_error_without_panicking() {
        assert!(matches!(
            RecordingConfig {
                device: Device::X11Grab,
                ..recording_config()
            }
            .make_command(false),
            Err(Error {
                kind: ErrorKind::PlatformUnavailable
            })
        ));
    }

    #[test]
    fn receiver_rejects_codec_missing_from_snapshot() {
        let caps = Capabilities {
            _decoders: vec![Decoder::H264],
            ..Default::default()
        };
        let generic = super::video_capabilities(None, Some(&caps._decoders), &[]);
        let result = CapabilityProbe::new(caps, generic).prepare_receiver(
            VideoMediaDescriptor::display(VideoCodec::Av1, 1920, 1080),
            &crate::types::ScreenshareConfig::default(),
        );
        assert_eq!(
            result,
            Err(VideoUnavailable::FormatUnavailable(
                super::VideoMediaFormat::MpegTs(VideoCodec::Av1)
            ))
        );
    }

    #[test]
    fn sender_start_rejects_encoder_removed_after_preflight() {
        let capabilities = Capabilities {
            encoders: vec![Encoder::Libx264],
            _decoders: Vec::new(),
            devices: vec![Device::GdiGrab],
        };

        let generic = super::video_capabilities(
            Some(&capabilities.encoders),
            Some(&capabilities._decoders),
            &capabilities.devices,
        );
        let result = prepare_sender(
            &recording_config(),
            &capabilities,
            generic.formats(super::VideoSource::Display).unwrap(),
        );

        assert_eq!(result, Err(VideoUnavailable::ConfigurationUnavailable));
    }

    #[test]
    fn sender_start_rejects_device_removed_after_preflight() {
        let capabilities = Capabilities {
            encoders: vec![Encoder::H264Nvenc],
            _decoders: Vec::new(),
            devices: vec![Device::DesktopDuplication],
        };

        let generic = super::video_capabilities(
            Some(&capabilities.encoders),
            Some(&capabilities._decoders),
            &capabilities.devices,
        );
        let result = prepare_sender(
            &recording_config(),
            &capabilities,
            generic.formats(super::VideoSource::Display).unwrap(),
        );

        assert_eq!(result, Err(VideoUnavailable::ConfigurationUnavailable));
    }

    #[test]
    fn sender_start_uses_directional_capability_when_receiver_is_unavailable() {
        let capabilities = Capabilities {
            encoders: vec![Encoder::H264Nvenc],
            _decoders: Vec::new(),
            devices: vec![Device::GdiGrab],
        };
        let generic =
            super::video_capabilities(Some(&capabilities.encoders), None, &capabilities.devices);

        let result = prepare_sender(
            &recording_config(),
            &capabilities,
            generic.formats(super::VideoSource::Display).unwrap(),
        );

        assert!(result.is_ok());
        assert_eq!(
            generic.receive,
            VideoCapabilityAvailability::Unavailable(VideoUnavailable::RuntimeUnavailable)
        );
    }
}
