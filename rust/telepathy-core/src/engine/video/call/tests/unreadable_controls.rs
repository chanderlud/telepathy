use super::coordinator::{Coordinator, admit, idle_port, newer_envelope, terminal};
use crate::engine::tests::display;
use crate::engine::video::call::CallVideo;
use crate::engine::video::{
    VIDEO_NEGOTIATION_TIMEOUT, VideoControl, VideoEnvelope, VideoRejectReason,
};
use crate::types::{VideoSessionId, VideoTerminalReason};
use tokio::time::Instant;

#[tokio::test(flavor = "multi_thread")]
async fn unreadable_controls_only_affect_their_own_session() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let live = VideoSessionId::new();
    let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
    assert_eq!(
        admit(&mut video, live, deadline).await,
        VideoControl::ready(live)
    );

    assert_eq!(
        video
            .receive(&newer_envelope(VideoControl::ready(live)))
            .await,
        Some(VideoControl::stop(live, VideoTerminalReason::Failed)),
        "a live session the peer can no longer describe ends"
    );
    assert_eq!(
        terminal(&mut call.lifecycle, live).await.terminal_reason,
        Some(VideoTerminalReason::Failed)
    );
    let unknown = VideoSessionId::new();
    assert_eq!(
        video
            .receive(&newer_envelope(VideoControl::ready(unknown)))
            .await,
        None,
        "unreadable replies to unknown sessions are ignored, so peers never loop"
    );
    assert_eq!(
        video
            .receive(&newer_envelope(VideoControl::offer(
                unknown,
                display(1280, 720)
            )))
            .await,
        Some(VideoControl::reject(
            unknown,
            VideoRejectReason::UnsupportedRevision
        ))
    );
    drop(video);
    call.close().await;
}

/// The peer offered a share this side can read, then sent something about it that it cannot.
#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_control_ends_a_share_that_is_still_being_prepared() {
    let call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    for unreadable in [
        VideoControl::ready as fn(VideoSessionId) -> VideoControl,
        |session_id| VideoControl::offer(session_id, display(1280, 720)),
    ] {
        let preparing = VideoSessionId::new();
        let offer = VideoEnvelope::seal(VideoControl::offer(preparing, display(1280, 720)));
        assert_eq!(video.receive(&offer).await, None);
        let other = newer_envelope(VideoControl::ready(VideoSessionId::new()));
        assert_eq!(video.receive(&other).await, None);
        assert!(
            video.admission.is_some(),
            "another session's control leaves the preparation alone"
        );

        assert_eq!(
            video.receive(&newer_envelope(unreadable(preparing))).await,
            Some(VideoControl::stop(preparing, VideoTerminalReason::Failed))
        );
        assert!(
            video.admission.is_none(),
            "no player starts for a share that has ended"
        );
    }
    drop(video);
    call.close().await;
}
