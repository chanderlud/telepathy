use super::{command_parts, recording_config};
use crate::engine::error::{Error, ErrorKind};
use crate::engine::video::platform::desktop_ffmpeg::prepare_sender;
use crate::engine::video::platform::desktop_ffmpeg::probe::video_capabilities;
use crate::engine::video::platform::{Device, Encoder};
use crate::engine::video::{VideoCodec, VideoMediaFormat, VideoSource};
use crate::types::{Capabilities, RecordingConfig, VideoCapabilityAvailability, VideoUnavailable};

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
fn native_capture_can_offer_media_before_desktop_size_is_known() {
    let caps = Capabilities {
        encoders: vec![Encoder::Libx264],
        devices: vec![Device::GdiGrab, Device::DesktopDuplication],
        ..Default::default()
    };
    let generic = video_capabilities(Some(&caps.encoders), None, &caps.devices);
    let formats = generic.formats(VideoSource::Display).unwrap();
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
    let formats = [VideoMediaFormat::MpegTs(VideoCodec::H264)];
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
    let formats = [VideoMediaFormat::MpegTs(VideoCodec::H264)];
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
fn sender_start_rejects_encoder_removed_after_preflight() {
    let capabilities = Capabilities {
        encoders: vec![Encoder::Libx264],
        _decoders: Vec::new(),
        devices: vec![Device::GdiGrab],
    };

    let generic = video_capabilities(
        Some(&capabilities.encoders),
        Some(&capabilities._decoders),
        &capabilities.devices,
    );
    let result = prepare_sender(
        &recording_config(),
        &capabilities,
        generic.formats(VideoSource::Display).unwrap(),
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

    let generic = video_capabilities(
        Some(&capabilities.encoders),
        Some(&capabilities._decoders),
        &capabilities.devices,
    );
    let result = prepare_sender(
        &recording_config(),
        &capabilities,
        generic.formats(VideoSource::Display).unwrap(),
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
    let generic = video_capabilities(Some(&capabilities.encoders), None, &capabilities.devices);

    let result = prepare_sender(
        &recording_config(),
        &capabilities,
        generic.formats(VideoSource::Display).unwrap(),
    );

    assert!(result.is_ok());
    assert_eq!(
        generic.receive,
        VideoCapabilityAvailability::Unavailable(VideoUnavailable::RuntimeUnavailable)
    );
}
