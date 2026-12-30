//! Finds out what the installed FFmpeg can capture, encode and decode.

use super::process::command;
use crate::engine::video::platform::codecs::usable_decoders;
use crate::engine::video::platform::{CapabilityProbe, Decoder, Device, Encoder};
use crate::engine::video::{VideoCodec, VideoMediaFormat, VideoSource};
use crate::types::{
    Capabilities, VideoCapabilities, VideoCapabilityAvailability, VideoSourceCapability,
    VideoUnavailable,
};
use std::process::Stdio;
use std::str::FromStr;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::timeout;

/// Probes run once per process (and again from settings), so they can afford a cold start.
const LISTING_TIMEOUT: Duration = Duration::from_secs(10);

const DECODE_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

// One 256x256 frame per codec, large enough for every hardware decoder's minimum size.
// Generated with: ffmpeg -f lavfi -i color=c=0x336699:s=256x256:r=25 -frames:v 1 -pix_fmt yuv420p
//   -c:v libx264 -profile:v baseline -f h264 | -c:v libx265 -f hevc | -c:v libaom-av1 -f ivf
const H264_PROBE: &[u8] = include_bytes!("samples/probe.h264");

const HEVC_PROBE: &[u8] = include_bytes!("samples/probe.hevc");

const AV1_PROBE: &[u8] = include_bytes!("samples/probe.ivf");

pub(super) async fn listing(mut command: Command, deadline: Duration) -> Option<String> {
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
pub(super) async fn decodes_probe_frame(decoder: Decoder) -> bool {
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

pub(super) fn video_codecs<T: FromStr>(listing: &str) -> Vec<T> {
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
pub(super) fn windows_devices(demuxers: &str, filters: &str) -> Vec<Device> {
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

pub(super) fn video_capabilities(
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
