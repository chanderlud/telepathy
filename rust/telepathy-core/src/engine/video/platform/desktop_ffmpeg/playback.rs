use super::process::{Startup, command, exit_result, finish, report_startup, require_media};
use crate::engine::error::ErrorKind;
use crate::engine::video::VideoWorkerStartup;
use crate::engine::video::platform::media_pipes::{
    forward_playback_frame, forward_playback_frames,
};
use crate::engine::video::platform::{PlaybackConfig, Result};
use std::process::Stdio;
use tokio::process::Command;
use tokio::select;
use tokio_util::sync::CancellationToken;
use tracing::{info, instrument};

impl PlaybackConfig {
    pub(super) fn make_command(&self) -> Command {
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

pub(super) async fn playback<S, E>(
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
                if forward_playback_frame(transport, &mut stdin).await? {
                    report_startup(&mut startup, VideoWorkerStartup::Ready);
                    forward_playback_frames(transport, &mut stdin).await?;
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
