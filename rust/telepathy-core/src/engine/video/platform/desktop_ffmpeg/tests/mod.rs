#[cfg(unix)]
mod capture;
mod capture_settings;
mod playback;
mod probe;

use crate::engine::video::platform::{Device, Encoder};
use crate::types::RecordingConfig;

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
