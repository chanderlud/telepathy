use super::coordinator::{Coordinator, admit, idle_port, start, terminal};
use crate::engine::call::port::VideoCommand;
use crate::engine::tests::display;
use crate::engine::video::call::{CallVideo, VideoAction};
use crate::engine::video::{
    VIDEO_NEGOTIATION_TIMEOUT, VideoCodec, VideoControl, VideoEnvelope, VideoMediaDescriptor,
    VideoPreamble, VideoRejectReason,
};
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use crate::types::VideoPhase;
use crate::types::{VideoSessionId, VideoStopOutcome, VideoTerminalReason};
use std::sync::Arc;
use std::time::Duration;
use tokio::select;
use tokio::sync::oneshot;
use tokio::time::{Instant, timeout};

#[tokio::test(flavor = "multi_thread")]
async fn a_share_that_starts_on_a_closed_connection_ends_with_the_transport() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let session_id = start(&mut video, call.peer, &mut call.control).await;
    call.local.close(0u32.into(), b"network lost");

    let ready = VideoEnvelope::seal(VideoControl::ready(session_id));
    assert_eq!(video.receive(&ready).await, None);

    assert_eq!(
        terminal(&mut call.lifecycle, session_id)
            .await
            .terminal_reason,
        Some(VideoTerminalReason::TransportEnded)
    );
    drop(video);
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn worker_that_ends_on_its_own_tells_the_peer() {
    use crate::engine::video::transport::write_preamble;
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let session_id = VideoSessionId::new();
    let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
    assert_eq!(
        admit(&mut video, session_id, deadline).await,
        VideoControl::ready(session_id)
    );

    // The peer opens the session's stream but describes different media, so the receiver fails
    // without any local stop request.
    let mut stream = call.remote.open_uni().await.unwrap();
    let hevc = VideoMediaDescriptor::display(VideoCodec::Hevc, 1280, 720);
    write_preamble(&mut stream, VideoPreamble::new(session_id, hevc))
        .await
        .unwrap();
    let ended = timeout(Duration::from_secs(5), async {
        loop {
            match video.next_action().await {
                VideoAction::Ended(ended, reason) => return (ended, reason),
                action => video
                    .apply(action, call.peer, &mut call.control)
                    .await
                    .unwrap(),
            }
        }
    })
    .await
    .expect("the receiver ends on its own");
    assert_eq!(ended, (session_id, VideoTerminalReason::Failed));
    video
        .apply(
            VideoAction::Ended(ended.0, ended.1),
            call.peer,
            &mut call.control,
        )
        .await
        .unwrap();

    assert_eq!(
        Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await,
        VideoControl::stop(session_id, VideoTerminalReason::Failed)
    );
    assert_eq!(
        terminal(&mut call.lifecycle, session_id)
            .await
            .terminal_reason,
        Some(VideoTerminalReason::Failed)
    );
    drop(video);
    call.close().await;
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[tokio::test(flavor = "multi_thread")]
async fn routed_stream_without_media_obeys_the_session_deadline_or_a_remote_stop() {
    use crate::engine::video::transport::write_preamble;
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());

    for reason in [VideoTerminalReason::Failed, VideoTerminalReason::Stopped] {
        let session_id = VideoSessionId::new();
        let deadline = Instant::now() + Duration::from_secs(1);
        assert_eq!(
            admit(&mut video, session_id, deadline).await,
            VideoControl::ready(session_id)
        );
        let mut stream = call.remote.open_uni().await.unwrap();
        write_preamble(
            &mut stream,
            VideoPreamble::new(session_id, display(1280, 720)),
        )
        .await
        .unwrap();
        if reason == VideoTerminalReason::Stopped {
            let stop = VideoEnvelope::seal(VideoControl::stop(session_id, reason));
            assert_eq!(video.receive(&stop).await, None);
        }
        // Keep the stream open without media until the receiver gives up or is stopped.
        // The bound only catches hangs; the 1s session deadline is what ends startup.
        let ended = timeout(Duration::from_secs(10), async {
            loop {
                select! {
                    action = video.next_action() => {
                        video.apply(action, call.peer, &mut call.control).await.unwrap();
                    }
                    Some(event) = call.lifecycle.recv() => {
                        if event.identity.session_id == session_id && event.phase == VideoPhase::Terminal {
                            return event;
                        }
                    }
                }
            }
        })
        .await
        .expect("startup ends within the session budget");
        assert_eq!(ended.terminal_reason, Some(reason));
        drop(stream);
    }
    drop(video);
    call.close().await;
}

/// Two stops of one share reach the call before its player has exited. One of them
/// stopped it, and the peer hears of it once.
#[tokio::test]
async fn a_second_stop_of_a_share_that_is_still_ending_finds_nothing_to_stop() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let session_id = VideoSessionId::new();
    let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
    assert_eq!(
        admit(&mut video, session_id, deadline).await,
        VideoControl::ready(session_id)
    );

    // Nothing between the two stops waits, so the player cannot exit before the second.
    let (first_result, first) = oneshot::channel();
    let (second_result, second) = oneshot::channel();
    for result in [first_result, second_result] {
        video
            .handle_command(
                call.peer,
                &mut call.control,
                VideoCommand::Stop { session_id, result },
            )
            .await
            .unwrap();
    }

    assert_eq!(first.await.unwrap(), VideoStopOutcome::Stopped);
    assert_eq!(second.await.unwrap(), VideoStopOutcome::NotFound);
    assert_eq!(
        Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await,
        VideoControl::stop(session_id, VideoTerminalReason::Stopped)
    );
    let next = start(&mut video, call.peer, &mut call.control).await;
    assert_eq!(
        Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await,
        VideoControl::offer(next, display(1920, 1080)),
        "the peer hears of the stop once"
    );
    drop(video);
    call.state.teardown().await;
    call.close().await;
}

/// The session is torn down between the admission of a share and the start of its player.
#[tokio::test(flavor = "multi_thread")]
async fn a_share_stopped_before_its_player_starts_is_refused() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let session_id = VideoSessionId::new();
    let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
    let sessions = Arc::clone(&call.state.video);

    // The stop queues behind the admission and ahead of the player's installation.
    let held = sessions.sessions.lock().await;
    let mut admitting = Box::pin(admit(&mut video, session_id, deadline));
    assert!(futures_util::poll!(&mut admitting).is_pending());
    let mut stopping = Box::pin(sessions.stop(session_id, VideoTerminalReason::Teardown));
    assert!(futures_util::poll!(&mut stopping).is_pending());
    drop(held);
    let (reply, _) = tokio::join!(admitting, stopping);

    let refused = VideoRejectReason::SessionUnavailable;
    assert_eq!(reply, VideoControl::reject(session_id, refused));
    assert_eq!(
        terminal(&mut call.lifecycle, session_id)
            .await
            .terminal_reason,
        Some(VideoTerminalReason::Teardown)
    );
    drop(video);
    call.close().await;
}
