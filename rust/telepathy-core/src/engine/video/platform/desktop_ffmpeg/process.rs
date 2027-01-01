use crate::engine::video::VideoWorkerStartup;
use crate::engine::video::platform::Result;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;
use tokio::process::{Child, Command};
use tokio::time::timeout;

#[cfg(target_os = "windows")]
const CREATION_FLAGS: u32 = 0x08000000;

pub(super) type Startup = tokio::sync::oneshot::Sender<VideoWorkerStartup>;

pub(super) fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    command.creation_flags(CREATION_FLAGS);
    command
}

pub(super) fn report_startup(startup: &mut Option<Startup>, event: VideoWorkerStartup) {
    if let Some(startup) = startup.take() {
        let _ = startup.send(event);
    }
}

pub(super) fn exit_result(status: ExitStatus) -> Result<()> {
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("video process exited with {status}")).into())
    }
}

// Drop the media pipe before waiting so a normally finishing child can observe EOF.
pub(super) async fn finish(child: &mut Child, transfer: Result<()>, cancelled: bool) -> Result<()> {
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

pub(super) fn require_media(ready: bool) -> Result<()> {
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
