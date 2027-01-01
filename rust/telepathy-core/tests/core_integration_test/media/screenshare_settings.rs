//! The screenshare settings as the app loads them from its storage at the start.
//!
//! The programs are found through PATH, which belongs to the process, so the tests rely on
//! nextest running each one in its own.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use telepathy_core::types::ScreenshareConfig;
use tokio::runtime::Runtime;

/// H.264 on NVIDIA, X11, 4 Mbit/s, 60 frames, 720 lines, and a window of 1280 by 720.
const STORED: [u8; 30] = [
    1, 1, 0, 0, 0, 4, 0, 0, 0, 0, 9, 61, 0, 60, 0, 0, 0, 1, 208, 2, 0, 0, 0, 5, 0, 0, 208, 2, 0, 0,
];

struct ScratchDir(PathBuf);

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The first share must not wait for FFmpeg, so loading the settings already asks it.
#[test]
fn stored_settings_are_loaded_and_ffmpeg_is_asked_in_advance() {
    let name = format!("screenshare-{}", uuid::Uuid::new_v4());
    let scratch = ScratchDir(std::env::temp_dir().join(name));
    fs::create_dir(&scratch.0).unwrap();
    let ffmpeg = scratch.0.join("ffmpeg");
    let asked = scratch.0.join("asked");
    fs::write(
        &ffmpeg,
        format!(
            "#!/bin/sh\necho ' V....D libx264 H.264'\necho \"$*\" >> '{}'\n",
            asked.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&ffmpeg, fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap();
    // SAFETY: no other thread of this process has started yet.
    unsafe { std::env::set_var("PATH", format!("{}:{path}", scratch.0.display())) };
    let runtime = Runtime::new().unwrap();
    let defaults = ScreenshareConfig::default().to_bytes().unwrap();

    let config = runtime.block_on(ScreenshareConfig::new(STORED.to_vec()));
    let deadline = Instant::now() + Duration::from_secs(20);
    while !fs::read_to_string(&asked).is_ok_and(|asked| asked.contains("-encoders")) {
        assert!(Instant::now() < deadline, "FFmpeg was not asked");
        std::thread::sleep(Duration::from_millis(10));
    }

    assert_eq!(config.to_bytes().unwrap(), STORED);
    let recording = runtime.block_on(config.recording_config()).unwrap();
    assert_eq!(recording.encoder(), "h264_nvenc");
    assert_eq!(recording.height(), Some(720));
    let encoders = runtime.block_on(config.capabilities()).encoders();
    assert_eq!(encoders, ["libx264"]);

    // A new profile has stored nothing yet.
    let damaged = [&[][..], &STORED[..29], &[1, 0xff, 0, 0, 0], b"\0"];
    for stored in damaged {
        let config = runtime.block_on(ScreenshareConfig::new(stored.to_vec()));
        assert!(runtime.block_on(config.recording_config()).is_none());
        assert_eq!(config.to_bytes().unwrap(), defaults, "stored as {stored:?}");
    }
}
