use super::process::{Startup, command, finish, report_startup, require_media};
use crate::engine::error::ErrorKind;
use crate::engine::video::platform::media_pipes::{forward_capture_chunk, forward_capture_chunks};
use crate::engine::video::platform::{Device, Encoder, Result};
use crate::engine::video::{
    MAX_VIDEO_DIMENSION, VIDEO_NEGOTIATION_TIMEOUT, VideoMediaDescriptor, VideoMediaFormat,
    VideoWorkerStartup,
};
use crate::types::{Capabilities, RecordingConfig, VideoUnavailable};
use bytes::Bytes;
use std::process::{ExitStatus, Stdio};
use tokio::process::Command;
use tokio::select;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::{info, instrument};

impl RecordingConfig {
    fn fixed_input_size(&self) -> bool {
        matches!(self.encoder, Encoder::H264Nvenc | Encoder::H264Qsv)
    }

    pub(super) fn media_dimensions(&self) -> (u32, u32) {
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
    pub(super) fn make_command(&self, test: bool) -> Result<Command> {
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

pub(super) async fn capture<S>(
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
                if forward_capture_chunk(&mut stdout, transport).await? {
                    report_startup(&mut startup, VideoWorkerStartup::Ready);
                    forward_capture_chunks(&mut stdout, transport).await?;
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
