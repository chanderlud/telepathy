use super::{
    Contact, NetworkConfig, NetworkSettings, NetworkSettingsField, RecordingConfig,
    ScreenshareConfig, ScreenshareConfigDisk,
};
use crate::engine::video::platform::{Device, Encoder};
use speedy::{Readable, Writable};
use telepathy_audio::sea::encoder::MAX_VBR_EFFORT;

const VALID_RELAY_A: &str = "https://relay-us.iroh.example/";
const VALID_RELAY_B: &str = "https://relay-eu.iroh.example/";
const VALID_PKARR: &str = "https://pkarr.iroh.example/";

#[test]
fn a_contact_keeps_its_parts_and_a_volume_the_slider_can_show() {
    let peer = super::SecretKey::generate().public();
    let load = |volume| {
        let id = "0b6f0a52".to_string();
        Contact::from_parts(id, "Žofie".into(), peer.to_string(), volume).unwrap()
    };
    for (stored, loaded) in [
        (-15.0, -15.0),
        (3.5, 3.5),
        (15.0, 15.0),
        (-15.1, 0.0),
        (15.1, 0.0),
        (f32::NAN, 0.0),
        (f32::INFINITY, 0.0),
    ] {
        assert_eq!(load(stored).output_volume(), loaded, "stored as {stored}");
    }
    let mut contact = load(2.0);
    for (set, volume) in [
        (-4.25, -4.25),
        (-15.1, -15.0),
        (90.0, 15.0),
        (f32::NAN, 0.0),
        (f32::NEG_INFINITY, 0.0),
    ] {
        contact.set_output_volume(set);
        assert_eq!(contact.output_volume(), volume, "set to {set}");
    }
    contact.set_nickname("Žofie Nováková".into());
    let copy = contact.pub_clone();
    assert_eq!(copy.id(), "0b6f0a52");
    assert_eq!(copy.nickname(), "Žofie Nováková");
    assert_eq!(copy.peer_id(), peer.to_string());
    assert_eq!(copy.get_peer_id(), peer);

    let (first, second) = (
        Contact::new("A".into(), peer.to_string()).unwrap(),
        Contact::new("B".into(), peer.to_string()).unwrap(),
    );
    assert_ne!(first.id(), second.id());
    assert!(Contact::new("A".into(), "Žofie".into()).is_err());
    assert!(Contact::from_parts("1".into(), "A".into(), String::new(), 0.0).is_err());
}

#[test]
fn a_chat_message_shows_local_time_and_is_exported_in_utc() {
    use chrono::TimeZone;
    let evening = chrono::Local
        .with_ymd_and_hms(2026, 3, 4, 21, 5, 0)
        .unwrap();
    let message = super::ChatMessage {
        text: "Probe um sechs".into(),
        receiver: super::SecretKey::generate().public(),
        timestamp: evening,
        attachments: vec![crate::engine::session::messages::Attachment {
            name: "Partitur.pdf".into(),
            data: vec![1, 2, 3],
        }],
    };

    assert_eq!(message.time(), " 9:05 PM");
    assert_eq!(
        message.attachments(),
        [("Partitur.pdf".to_string(), vec![1, 2, 3])]
    );
    let exported = serde_json::to_value(&message).unwrap();
    let time = exported["time"].as_str().unwrap();
    assert!(time.ends_with(".000Z"), "{time}");
    let parsed = chrono::DateTime::parse_from_rfc3339(time).unwrap();
    assert_eq!(parsed, evening);
}

#[test]
fn capabilities_name_encoders_and_devices_for_the_settings() {
    let capabilities = super::Capabilities {
        encoders: vec![Encoder::Libx264, Encoder::HevcNvenc],
        _decoders: Vec::new(),
        devices: vec![Device::DesktopDuplication, Device::GdiGrab],
    };
    assert_eq!(capabilities.encoders(), ["libx264", "hevc_nvenc"]);
    assert_eq!(capabilities.devices(), ["Desktop Duplication", "GDI Grab"]);
}

/// Peers with other versions send and read these numbers.
#[test]
fn each_video_codec_and_reason_keeps_its_number() {
    use super::{VideoCodec, VideoTerminalReason};
    let codecs = [VideoCodec::H264, VideoCodec::Hevc, VideoCodec::Av1];
    for (number, codec) in codecs.into_iter().enumerate() {
        let bytes = (number as u32).to_le_bytes();
        assert_eq!(codec.write_to_vec().unwrap(), bytes, "{codec:?}");
        assert_eq!(VideoCodec::read_from_buffer(&bytes).unwrap(), codec);
    }
    let reasons = [
        VideoTerminalReason::Stopped,
        VideoTerminalReason::Rejected,
        VideoTerminalReason::Failed,
        VideoTerminalReason::TransportEnded,
        VideoTerminalReason::Teardown,
    ];
    for (number, reason) in reasons.into_iter().enumerate() {
        let bytes = (number as u32).to_le_bytes();
        assert_eq!(reason.write_to_vec().unwrap(), bytes, "{reason:?}");
        assert_eq!(
            VideoTerminalReason::read_from_buffer(&bytes).unwrap(),
            reason
        );
    }
    assert!(VideoCodec::read_from_buffer(&3_u32.to_le_bytes()).is_err());
    assert!(VideoTerminalReason::read_from_buffer(&5_u32.to_le_bytes()).is_err());
}

#[test]
fn a_vbr_effort_above_the_maximum_is_lowered() {
    let config = super::CodecConfig {
        vbr_effort: u8::MAX,
        ..super::CodecConfig::new(true, true, 4.5)
    };
    let limited = config.within_limits();
    assert_eq!(limited.vbr_effort, MAX_VBR_EFFORT);
    assert_eq!(
        super::CodecConfig {
            vbr_effort: u8::MAX,
            ..limited
        },
        config
    );
}

#[test]
fn clearing_attachments_frees_their_memory() {
    let mut message = super::ChatMessage {
        text: "Partitur".into(),
        receiver: super::SecretKey::generate().public(),
        timestamp: chrono::Local::now(),
        attachments: vec![crate::engine::session::messages::Attachment {
            name: "clip.bin".into(),
            data: vec![0xa5; 1024 * 1024],
        }],
    };

    message.clear_attachments();

    assert_eq!(message.attachments[0].name, "clip.bin");
    assert_eq!(message.attachments[0].data.capacity(), 0);
}

#[cfg(not(target_os = "windows"))]
#[tokio::test]
async fn fresh_profile_reports_adapter_reason_before_missing_settings() {
    let config = ScreenshareConfig::default();
    let source = super::VideoSource::Display;
    let reason = config.prepare_video_sender(source).await.unwrap_err();
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    assert!(matches!(
        reason,
        super::VideoUnavailable::SourceUnavailable(super::VideoSource::Display)
            | super::VideoUnavailable::RuntimeUnavailable
    ));
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    assert_eq!(reason, super::VideoUnavailable::PlatformUnsupported);
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn a_video_setting_out_of_range_is_refused_by_name_and_keeps_the_settings() {
    let config = ScreenshareConfig::default();
    let error = |bitrate, framerate, height| {
        let config = config.clone();
        async move {
            config
                .update_recording_config(
                    "h264_nvenc".into(),
                    "X11 Grab".into(),
                    bitrate,
                    framerate,
                    height,
                )
                .await
                .unwrap_err()
                .message
        }
    };
    for bitrate in [0, 499_999, 10_000_001, u32::MAX] {
        let message = error(bitrate, 60, Some(720)).await;
        assert!(message.contains("bitrate must be"), "{bitrate}: {message}");
    }
    for framerate in [0, 241, u32::MAX] {
        let message = error(4_000_000, framerate, None).await;
        assert!(
            message.contains("framerate must be"),
            "{framerate}: {message}"
        );
    }
    for height in [0, 16_385, u32::MAX] {
        let message = error(4_000_000, 60, Some(height)).await;
        assert!(message.contains("height must be"), "{height}: {message}");
    }
    // These are in range, so the settings get as far as a device this build cannot capture.
    for (bitrate, framerate, height) in [
        (500_000, 1, None),
        (10_000_000, 240, Some(1)),
        (4_000_000, 60, Some(16_384)),
    ] {
        assert_eq!(
            error(bitrate, framerate, height).await,
            "Invalid configuration"
        );
    }
    assert!(config.recording_config().await.is_none());
}

#[tokio::test]
async fn a_stored_video_bitrate_is_brought_into_range() {
    for (stored, loaded) in [
        (1, 500_000),
        (500_000, 500_000),
        (10_000_000, 10_000_000),
        (u32::MAX, 10_000_000),
    ] {
        let config = ScreenshareConfig::from(ScreenshareConfigDisk {
            recording_config: Some(RecordingConfig {
                encoder: Encoder::H264Nvenc,
                device: Device::X11Grab,
                bitrate: stored,
                framerate: 60,
                height: None,
            }),
            width: 1_280,
            height: 720,
        });

        assert_eq!(
            config.recording_config().await.unwrap().bitrate(),
            loaded,
            "stored as {stored}"
        );
    }
}

/// FFmpeg and ffplay refuse these values, and the settings page cannot show or change a
/// stored height or window size.
#[tokio::test]
async fn stored_screenshare_values_that_ffmpeg_refuses_are_replaced() {
    let load = |framerate, capture_height, width, height| {
        let stored = ScreenshareConfigDisk {
            recording_config: Some(RecordingConfig {
                encoder: Encoder::H264Nvenc,
                device: Device::GdiGrab,
                bitrate: 4_000_000,
                framerate,
                height: capture_height,
            }),
            width,
            height,
        };
        let bytes = stored.write_to_vec().unwrap();
        ScreenshareConfig::from(ScreenshareConfigDisk::read_from_buffer(&bytes).unwrap())
    };
    for (stored, loaded) in [(0, 1), (1, 1), (120, 120), (240, 240), (u32::MAX, 240)] {
        let recording = load(stored, None, 1280, 720).recording_config().await;
        assert_eq!(recording.unwrap().framerate(), loaded, "stored as {stored}");
    }
    for (stored, loaded) in [
        (Some(0), None),
        (Some(1), Some(1)),
        (Some(16_384), Some(16_384)),
        (Some(16_385), None),
        (Some(u32::MAX), None),
        (None, None),
    ] {
        let recording = load(60, stored, 1280, 720).recording_config().await;
        assert_eq!(recording.unwrap().height(), loaded, "stored as {stored:?}");
    }
    for (stored, loaded) in [
        ((1, 1), (1, 1)),
        ((16_384, 16_384), (16_384, 16_384)),
        ((0, 720), (1280, 720)),
        ((1280, 0), (1280, 720)),
        ((16_385, 900), (1280, 720)),
        ((1600, u32::MAX), (1280, 720)),
    ] {
        let config = load(60, None, stored.0, stored.1);
        assert_eq!(
            (config.width, config.height),
            loaded,
            "stored as {stored:?}"
        );
    }
}

#[test]
fn screenshare_disk_bytes_preserve_desktop_recording_values() {
    let disk = ScreenshareConfigDisk {
        recording_config: Some(RecordingConfig {
            encoder: Encoder::H264Nvenc,
            device: Device::X11Grab,
            bitrate: 4_000_000,
            framerate: 60,
            height: Some(720),
        }),
        width: 1_280,
        height: 720,
    };

    let bytes = disk.write_to_vec().expect("serialize legacy settings");

    assert_eq!(
        bytes,
        [
            1, 1, 0, 0, 0, 4, 0, 0, 0, 0, 9, 61, 0, 60, 0, 0, 0, 1, 208, 2, 0, 0, 0, 5, 0, 0, 208,
            2, 0, 0,
        ]
    );
}

#[test]
fn old_screenshare_bytes_load_and_roundtrip_exactly() {
    let old_bytes = [
        1, 1, 0, 0, 0, 4, 0, 0, 0, 0, 9, 61, 0, 60, 0, 0, 0, 1, 208, 2, 0, 0, 0, 5, 0, 0, 208, 2,
        0, 0,
    ];

    let disk = ScreenshareConfigDisk::read_from_buffer(&old_bytes)
        .expect("load persisted screenshare settings");
    let config = ScreenshareConfig::from(disk);

    assert_eq!(
        config.to_bytes().expect("roundtrip screenshare settings"),
        old_bytes
    );
    let recording = config
        .recording_config
        .blocking_read()
        .clone()
        .expect("persisted recording config");
    assert_eq!(recording.encoder(), "h264_nvenc");
    assert_eq!(recording.device(), "X11 Grab");
    assert_eq!(recording.bitrate(), 4_000_000);
    assert_eq!(recording.framerate(), 60);
    assert_eq!(recording.height(), Some(720));
    assert_eq!(config.width, 1_280);
    assert_eq!(config.height, 720);
}

fn full_settings() -> NetworkSettings {
    NetworkSettings {
        listen_port: 40_142,
        bind_addresses: vec!["0.0.0.0".into(), "::1".into()],
        relays: Some(vec![VALID_RELAY_A.into(), VALID_RELAY_B.into()]),
        pkarr_relay: Some(VALID_PKARR.into()),
    }
}

/// The relays come back in the order of the map, so they are compared sorted.
fn read_back(settings: NetworkSettings) -> NetworkSettings {
    let mut settings = NetworkConfig::new(settings)
        .expect("valid settings")
        .settings();
    if let Some(relays) = &mut settings.relays {
        relays.sort();
    }
    settings
}

#[test]
fn network_settings_read_back_as_they_were_given() {
    let mut full = full_settings();
    full.relays.as_mut().unwrap().sort();
    for settings in [full, NetworkSettings::default()] {
        assert_eq!(read_back(settings.clone()), settings);
    }
    for listen_port in [0, 1, 65_535] {
        let settings = NetworkSettings {
            listen_port,
            ..full_settings()
        };
        assert_eq!(read_back(settings).listen_port, listen_port);
    }
}

#[test]
fn refused_network_settings_change_nothing() {
    let config = NetworkConfig::new(full_settings()).unwrap();
    let before = config.settings();
    let defaults = || NetworkSettings::default().try_into().unwrap();

    assert_eq!(
        config.replace_if_admitted(defaults(), || Err::<(), _>("in a call")),
        Err("in a call")
    );
    assert_eq!(config.settings(), before);
    assert_eq!(
        config.replace_if_admitted(defaults(), || Ok::<_, ()>(7)),
        Ok(7)
    );
    assert_eq!(config.clone().settings(), NetworkSettings::default());
}

#[test]
fn urls_read_back_in_the_form_the_backend_writes() {
    let settings = NetworkSettings {
        relays: Some(vec!["https://relay-us.iroh.example".into()]),
        pkarr_relay: Some("https://pkarr.iroh.example".into()),
        ..NetworkSettings::default()
    };

    let written = read_back(settings);

    assert_eq!(written.relays, Some(vec![VALID_RELAY_A.into()]));
    assert_eq!(written.pkarr_relay.as_deref(), Some(VALID_PKARR));
}

/// The app publishes its relay's URL in a record that anyone with its Peer ID can read.
#[test]
fn a_password_in_a_url_is_kept_for_discovery_and_never_for_a_relay() {
    let url = "https://amina:s3cret@iroh.example:8443/";
    let written = read_back(NetworkSettings {
        relays: Some(vec![url.into()]),
        pkarr_relay: Some(url.into()),
        ..NetworkSettings::default()
    });

    assert_eq!(written.relays.unwrap(), ["https://iroh.example:8443/"]);
    assert_eq!(written.pkarr_relay.as_deref(), Some(url));
}

#[test]
fn a_slash_at_the_end_of_the_discovery_path_makes_no_difference() {
    for (url, expected) in [
        ("https://iroh.example/pkarr/", "https://iroh.example/pkarr"),
        ("https://iroh.example/pkarr", "https://iroh.example/pkarr"),
        ("https://iroh.example/", "https://iroh.example/"),
        (
            "https://iroh.example/?key=a/",
            "https://iroh.example/?key=a/",
        ),
    ] {
        let written = read_back(NetworkSettings {
            pkarr_relay: Some(url.into()),
            ..NetworkSettings::default()
        });

        assert_eq!(written.pkarr_relay.as_deref(), Some(expected));
    }
}

#[test]
fn both_server_settings_allow_http_only_on_local_networks() {
    for url in [
        "https://relay.example.org",
        "http://localhost:3340",
        "http://LOCALHOST.:8080/pkarr",
        "http://127.0.0.2",
        "http://10.0.0.1",
        "http://172.31.255.254",
        "http://192.168.254.2:8080/pkarr",
        "http://[::1]",
        "http://[fd12::1]",
        "http://0x7f.1",
        "http://2130706433",
        "http://012.0.0.1",
        "http://localhost#@relay.example.org",
        "http://localhost:0",
    ] {
        assert!(super::is_allowed_server_url(url.into()), "{url}");
        let settings = NetworkSettings {
            relays: Some(vec![url.into()]),
            pkarr_relay: Some(url.into()),
            ..NetworkSettings::default()
        };
        NetworkConfig::new(settings).unwrap();
    }
    for url in [
        "http://relay.example.org",
        "http://localhost.example.org",
        "http://127.0.0.1@relay.example.org",
        "http://172.32.0.1",
        "http://192.0.2.2",
        "http://[2606:4700:4700::1111]",
        "http://[::ffff:8.8.8.8]",
        "http://[::ffff:127.0.0.1]",
        "http://010.0.0.1",
        "http://0x08080808",
        "http://0.0.0.0",
        "http://169.254.0.1",
        "http://100.64.0.1",
        "http://[fe80::1]",
        "http://192.167.255.255",
        "http://localhost..",
        "http://localhost%2eexample.org",
        "http://localhost:65536",
        " https://relay.example.org",
        "ht\ntps://relay.example.org",
        "ws://localhost",
        "file:///tmp/relay",
        "https:relay.example.org",
        "https:///missing-host",
    ] {
        assert!(!super::is_allowed_server_url(url.into()), "{url}");
        let relays = NetworkSettings {
            relays: Some(vec![VALID_RELAY_A.into(), url.into()]),
            ..full_settings()
        };
        let pkarr = NetworkSettings {
            pkarr_relay: Some(url.into()),
            ..full_settings()
        };
        for (settings, field) in [
            (relays, NetworkSettingsField::Relays),
            (pkarr, NetworkSettingsField::PkarrRelay),
        ] {
            let error = NetworkConfig::new(settings).unwrap_err();
            assert_eq!(error.field, Some(field), "{url}");
        }
    }
}

#[test]
fn a_relay_map_cannot_introduce_a_public_http_server() {
    let config = NetworkConfig::default();
    let relays = iroh::RelayMap::try_from_iter([VALID_RELAY_A]).unwrap();
    config.set_relay_map(Some(relays.clone())).unwrap();
    let original = config.settings();
    let url: iroh::RelayUrl = "http://public.example.org".parse().unwrap();
    relays.insert(url.clone(), std::sync::Arc::new(url.into()));
    assert_eq!(config.settings(), original);
    let error = config.set_relay_map(Some(relays)).unwrap_err();
    assert_eq!(error.field, Some(NetworkSettingsField::Relays));
    assert_eq!(config.settings(), original);
}

#[test]
fn a_setting_that_cannot_be_read_is_named() {
    let with_relays = |urls: &[&str]| NetworkSettings {
        relays: Some(urls.iter().map(ToString::to_string).collect()),
        ..full_settings()
    };
    let with_addresses = |addresses: &[&str]| NetworkSettings {
        bind_addresses: addresses.iter().map(ToString::to_string).collect(),
        ..full_settings()
    };
    let with_pkarr = |url: &str| NetworkSettings {
        pkarr_relay: Some(url.into()),
        ..full_settings()
    };
    use NetworkSettingsField::*;
    for (settings, field) in [
        (with_addresses(&["not-an-ip"]), BindAddresses),
        (with_addresses(&["127.0.0.1", "256.0.0.1"]), BindAddresses),
        (with_addresses(&[""]), BindAddresses),
        (with_relays(&["not a url"]), Relays),
        (with_relays(&["relay.example.com"]), Relays),
        (with_relays(&[VALID_RELAY_A, "http:// bad url"]), Relays),
        (with_pkarr("pkarr.example.com"), PkarrRelay),
        (with_pkarr("://no-scheme"), PkarrRelay),
    ] {
        let error = NetworkConfig::new(settings.clone()).expect_err("invalid settings");

        assert_eq!(error.field, Some(field), "{settings:?}");
        assert!(!error.message.is_empty());
    }
}
