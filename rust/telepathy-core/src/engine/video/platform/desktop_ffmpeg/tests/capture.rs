#[cfg(target_os = "linux")]
use super::recording_config;
use crate::engine::video::platform::desktop_ffmpeg::capture::capture;
#[cfg(target_os = "linux")]
use crate::engine::video::platform::desktop_ffmpeg::capture::run_sender;
#[cfg(unix)]
use crate::engine::video::platform::desktop_ffmpeg::process::{command, finish};

#[cfg(target_os = "linux")]
#[tokio::test]
async fn capture_rejected_by_ffmpeg_fails_before_ready() {
    let config = recording_config();
    let (startup, event) = tokio::sync::oneshot::channel();
    let mut sink = futures_util::sink::drain();
    let result = run_sender(
        &mut sink,
        &tokio_util::sync::CancellationToken::new(),
        config,
        startup,
    )
    .await;
    assert_eq!(
        event.await.unwrap(),
        crate::engine::video::VideoWorkerStartup::Failed
    );
    assert!(result.is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn capture_forwards_media_and_preserves_late_process_failure() {
    let mut command = command("sh");
    command.args(["-c", "printf encoded-media; exit 23"]);
    use futures_util::StreamExt;
    use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};
    let (writer, reader) = tokio::io::duplex(128);
    let mut chunks = FramedWrite::new(writer, LengthDelimitedCodec::new());
    let (startup, event) = tokio::sync::oneshot::channel();
    let result = capture(
        Ok(command),
        &mut chunks,
        &tokio_util::sync::CancellationToken::new(),
        startup,
    )
    .await;
    assert_eq!(
        event.await.unwrap(),
        crate::engine::video::VideoWorkerStartup::Ready
    );
    drop(chunks);
    let mut frames = FramedRead::new(reader, LengthDelimitedCodec::new());
    let mut received = Vec::new();
    while let Some(frame) = frames.next().await {
        received.extend_from_slice(&frame.unwrap());
    }
    assert_eq!(&received, b"encoded-media");
    assert!(result.unwrap_err().to_string().contains("23"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_capture_that_ends_by_itself_or_is_stopped_is_no_failure() {
    use crate::engine::video::VideoWorkerStartup::{Failed, Ready};
    let running = tokio_util::sync::CancellationToken::new();
    let stopped = tokio_util::sync::CancellationToken::new();
    stopped.cancel();
    for (stop, reported) in [(running, Ready), (stopped, Failed)] {
        let mut command = command("sh");
        command.args(["-c", "printf encoded-media"]);
        let (startup, event) = tokio::sync::oneshot::channel();
        let mut sink = futures_util::sink::drain();

        let result = capture(Ok(command), &mut sink, &stop, startup).await;

        assert_eq!(event.await.unwrap(), reported);
        result.unwrap();
    }
}

/// The transfer fails because the process has gone, so the process knows the reason.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_process_explains_a_failed_transfer_unless_it_was_stopped() {
    let mut child = command("sh").args(["-c", "exit 23"]).spawn().unwrap();
    child.wait().await.unwrap();
    let broken_pipe = Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe).into());

    let failed = finish(&mut child, broken_pipe, false).await;

    assert!(failed.unwrap_err().to_string().contains("23"));
    finish(&mut child, Ok(()), true).await.unwrap();
}

/// A process that closes its output but keeps running must not outlive its share.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_capture_that_does_not_exit_after_its_media_is_killed() {
    let pid_file = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let mut command = command("sh");
    let script = format!(
        "echo $$ > '{}'; printf encoded-media; exec >&-; exec sleep 600",
        pid_file.display()
    );
    command.args(["-c", &script]);
    let (startup, event) = tokio::sync::oneshot::channel();
    let mut sink = futures_util::sink::drain();

    let result = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        capture(Ok(command), &mut sink, &Default::default(), startup),
    )
    .await
    .expect("the wait for the process is bounded");

    assert!(result.is_err());
    assert_eq!(
        event.await.unwrap(),
        crate::engine::video::VideoWorkerStartup::Ready
    );
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    std::fs::remove_file(&pid_file).unwrap();
    assert!(!std::path::Path::new("/proc").join(pid.trim()).exists());
}

#[cfg(unix)]
#[tokio::test]
async fn sender_only_becomes_ready_after_transport_accepts_media() {
    let mut command = command("sh");
    command.args(["-c", "printf encoded-media"]);
    let (output, input) = tokio::io::duplex(128);
    drop(input);
    let mut transport =
        tokio_util::codec::FramedWrite::new(output, tokio_util::codec::LengthDelimitedCodec::new());
    let (startup, event) = tokio::sync::oneshot::channel();

    let result = capture(
        Ok(command),
        &mut transport,
        &tokio_util::sync::CancellationToken::new(),
        startup,
    )
    .await;

    assert_eq!(
        event.await.unwrap(),
        crate::engine::video::VideoWorkerStartup::Failed
    );
    assert!(result.is_err());
}
