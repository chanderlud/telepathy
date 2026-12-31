use super::coordinator::{Coordinator, admit, idle_port, recording, start, terminal};
use crate::engine::call::port::{CALL_VIDEO_CAPACITY, VideoCommand};
use crate::engine::tests::display;
use crate::engine::video::call::CallVideo;
use crate::engine::video::{VIDEO_NEGOTIATION_TIMEOUT, VideoControl, VideoEnvelope};
use crate::types::{
    VideoPhase, VideoSessionId, VideoStartOutcome, VideoStopOutcome, VideoTerminalReason,
};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::channel;
use tokio::sync::oneshot;
use tokio::time::{Instant, timeout};

#[tokio::test(flavor = "multi_thread")]
async fn call_end_reports_teardown_for_a_receiver_still_waiting_for_media() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let session_id = VideoSessionId::new();
    let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
    assert_eq!(
        admit(&mut video, session_id, deadline).await,
        VideoControl::ready(session_id)
    );

    // The call controller exits first, dropping the stream router, then tears down video.
    drop(video);
    assert!(
        timeout(
            Duration::from_millis(200),
            terminal(&mut call.lifecycle, session_id)
        )
        .await
        .is_err(),
        "a closed router alone must not end the receiver as a failure"
    );
    call.state
        .video
        .stop_all(VideoTerminalReason::Teardown)
        .await;

    assert_eq!(
        terminal(&mut call.lifecycle, session_id)
            .await
            .terminal_reason,
        Some(VideoTerminalReason::Teardown)
    );
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn call_end_abandons_playback_preparation_and_ends_unanswered_offers() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let offered = start(&mut video, call.peer, &mut call.control).await;
    let remote = VideoSessionId::new();
    let offer = VideoEnvelope::seal(VideoControl::offer(remote, display(1280, 720)));
    assert_eq!(
        video.receive(&offer).await,
        None,
        "playback preparation begins"
    );
    // Hold preparation open, as a platform still probing for a decoder would.
    let (held, abandoned) = oneshot::channel::<()>();
    video
        .admission
        .as_mut()
        .expect("the offer is preparing")
        .prepare = Box::pin(async move {
        let _held = held;
        std::future::pending().await
    });

    timeout(Duration::from_secs(5), video.shut_down())
        .await
        .expect("call end does not wait for playback preparation");

    assert!(
        abandoned.await.is_err(),
        "the preparation future was dropped"
    );
    assert_eq!(
        terminal(&mut call.lifecycle, offered).await.terminal_reason,
        Some(VideoTerminalReason::Teardown)
    );
    let later: Vec<_> = std::iter::from_fn(|| call.lifecycle.try_recv().ok()).collect();
    assert!(
        later.is_empty(),
        "the remote offer never became a session: {later:?}"
    );
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_video_commands_are_answered_when_the_call_closes() {
    let mut call = Coordinator::connect().await;
    let (commands, receiver) = channel(CALL_VIDEO_CAPACITY);
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, receiver);
    let (start_result, started) = oneshot::channel();
    commands
        .send(VideoCommand::Start {
            config: recording(),
            descriptor: display(1920, 1080),
            result: start_result,
        })
        .await
        .unwrap();
    let (stop_result, stopped) = oneshot::channel();
    commands
        .send(VideoCommand::Stop {
            session_id: VideoSessionId::new(),
            result: stop_result,
        })
        .await
        .unwrap();

    video.close_commands();

    // Bounded so a command left unanswered fails here instead of hanging.
    let answered = Duration::from_millis(500);
    assert_eq!(
        timeout(answered, started).await.unwrap().unwrap(),
        VideoStartOutcome::NoSession
    );
    assert_eq!(
        timeout(answered, stopped).await.unwrap().unwrap(),
        VideoStopOutcome::NotFound
    );
    assert!(commands.is_closed());
    let (late_result, _late) = oneshot::channel();
    assert!(
        commands
            .send(VideoCommand::Stop {
                session_id: VideoSessionId::new(),
                result: late_result,
            })
            .await
            .is_err(),
        "a closed call admits no further commands"
    );
    video.shut_down().await;
    assert!(
        call.lifecycle.try_recv().is_err(),
        "a settled start never offered a session"
    );
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_stop_during_call_end_reports_one_terminal_event() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let session_id = VideoSessionId::new();
    let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
    assert_eq!(
        admit(&mut video, session_id, deadline).await,
        VideoControl::ready(session_id)
    );

    // The receiver's worker is installed and waiting for media. The call ends
    // while the frontend stops the same session and the session is torn down.
    let sessions = Arc::clone(&call.state.video);
    timeout(Duration::from_secs(5), async {
        tokio::join!(
            video.shut_down(),
            sessions.stop(session_id, VideoTerminalReason::Stopped),
            call.state.teardown(),
        )
    })
    .await
    .expect("every stop waits for the same worker join");

    let terminals: Vec<_> = std::iter::from_fn(|| call.lifecycle.try_recv().ok())
        .filter(|event| {
            event.identity.session_id == session_id && event.phase == VideoPhase::Terminal
        })
        .collect();
    assert_eq!(terminals.len(), 1, "{terminals:?}");
    assert!(matches!(
        terminals[0].terminal_reason,
        Some(VideoTerminalReason::Teardown | VideoTerminalReason::Stopped)
    ));
    call.close().await;
}
