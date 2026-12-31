#[cfg(unix)]
use crate::engine::video::platform::desktop_ffmpeg::probe::listing;
use crate::engine::video::platform::desktop_ffmpeg::probe::{
    decodes_probe_frame, video_codecs, windows_devices,
};
use crate::engine::video::platform::{Decoder, Device, Encoder};

#[test]
fn only_video_lines_of_a_listing_name_codecs() {
    let listing = " V....D libx264              libx264 H.264\n \
         VF...D h264_nvenc           NVIDIA NVENC\n \
         A....D libx265              not a video line\n \
         V..... libvpx-vp9           not supported here\n \
         V.... hevc_nvenc            five flags\n \
         V......\n\n V..... av1_qsv\n";
    assert_eq!(
        video_codecs::<Encoder>(listing),
        [Encoder::Libx264, Encoder::H264Nvenc, Encoder::Av1Qsv]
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
        assert!(decodes_probe_frame(decoder).await, "{decoder:?}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn failed_and_stalled_listings_never_advertise_codecs() {
    use std::time::Duration;
    use tokio::process::Command;
    let mut failed = Command::new("sh");
    failed.args(["-c", "echo ' V..... libx264 H.264'; exit 1"]);
    assert!(listing(failed, Duration::from_secs(2)).await.is_none());

    let mut stalled = Command::new("sleep");
    stalled.arg("60");
    assert!(
        tokio::time::timeout(
            Duration::from_secs(2),
            listing(stalled, Duration::from_millis(100))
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
        windows_devices(demuxers, filters),
        [Device::DesktopDuplication, Device::GdiGrab]
    );
    assert_eq!(windows_devices("", filters), [Device::DesktopDuplication]);
    assert_eq!(windows_devices(demuxers, ""), [Device::GdiGrab]);
    assert!(
        windows_devices(
            " D   x11grab    replaces gdigrab",
            " ... crop    replacement for ddagrab"
        )
        .is_empty()
    );
}
