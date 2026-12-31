use super::command_parts;
#[cfg(unix)]
use crate::engine::video::platform::desktop_ffmpeg::playback::playback;
use crate::engine::video::platform::desktop_ffmpeg::probe::video_capabilities;
#[cfg(unix)]
use crate::engine::video::platform::desktop_ffmpeg::process::command;
use crate::engine::video::platform::{CapabilityProbe, Decoder};
use crate::engine::video::{VideoCodec, VideoMediaDescriptor, VideoMediaFormat};
use crate::types::{Capabilities, VideoUnavailable};

/// Plays `media` through `script` as `ffplay` would be. Returns how playback ended and
/// what it reported about its start.
#[cfg(unix)]
async fn play(
    script: &str,
    media: impl futures_util::Stream<Item = std::io::Result<bytes::BytesMut>> + Unpin,
    stop: &tokio_util::sync::CancellationToken,
) -> (
    crate::engine::Result<()>,
    crate::engine::video::VideoWorkerStartup,
) {
    let mut command = command("sh");
    command.args(["-c", script]);
    let mut media = media;
    let (startup, event) = tokio::sync::oneshot::channel();
    let played = playback(command, &mut media, stop, startup).await;
    (played, event.await.unwrap())
}

#[cfg(unix)]
fn encoded_media() -> impl futures_util::Stream<Item = std::io::Result<bytes::BytesMut>> + Unpin {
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
    assert_eq!(startup, crate::engine::video::VideoWorkerStartup::Ready);
    played.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn a_player_that_exits_before_any_media_fails_the_share() {
    let silent = futures_util::stream::pending();

    let (played, startup) = play("exit 23", silent, &Default::default()).await;

    assert_eq!(startup, crate::engine::video::VideoWorkerStartup::Failed);
    assert!(played.unwrap_err().to_string().contains("23"));
}

#[cfg(unix)]
#[tokio::test]
async fn media_that_ends_before_its_first_bytes_fails_the_share() {
    let empty = futures_util::stream::empty();

    let (played, startup) = play("cat > /dev/null", empty, &Default::default()).await;

    assert_eq!(startup, crate::engine::video::VideoWorkerStartup::Failed);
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

#[test]
fn receiver_command_uses_local_decoder_and_window_size() {
    let descriptor = VideoMediaDescriptor::display(VideoCodec::H264, 1920, 1080);
    let caps = Capabilities {
        _decoders: vec![Decoder::H264Cuvid, Decoder::H264Qsv, Decoder::H264],
        ..Default::default()
    };
    let generic = video_capabilities(None, Some(&caps._decoders), &[]);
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

#[test]
fn receiver_rejects_codec_missing_from_snapshot() {
    let caps = Capabilities {
        _decoders: vec![Decoder::H264],
        ..Default::default()
    };
    let generic = video_capabilities(None, Some(&caps._decoders), &[]);
    let result = CapabilityProbe::new(caps, generic).prepare_receiver(
        VideoMediaDescriptor::display(VideoCodec::Av1, 1920, 1080),
        &crate::types::ScreenshareConfig::default(),
    );
    assert_eq!(
        result,
        Err(VideoUnavailable::FormatUnavailable(
            VideoMediaFormat::MpegTs(VideoCodec::Av1)
        ))
    );
}
