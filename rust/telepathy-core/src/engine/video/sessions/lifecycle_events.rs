use super::VideoSessions;
use crate::engine::frontend_events::FrontendEvents;
use crate::engine::runtime::spawn_task;
use iroh::PublicKey;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use tokio::sync::mpsc::unbounded_channel;

/// The video sessions of one peer session. A task hands their lifecycle events to the
/// dispatcher one at a time, so a stalled frontend holds one. The last ones of a call can
/// reach it after the call's end.
pub(in crate::engine) fn session_video(
    frontend: &FrontendEvents,
    peer: PublicKey,
) -> VideoSessions {
    let (events, mut video_events) = unbounded_channel();
    let dispatcher = frontend.clone();
    let waiting_events = frontend.waiting_video_events();
    let sessions = VideoSessions {
        waiting_events: Arc::clone(&waiting_events),
        ..VideoSessions::new(peer.to_string(), events)
    };
    spawn_task(async move {
        while let Some(event) = video_events.recv().await {
            dispatcher.video(event).await;
            waiting_events.fetch_sub(1, Relaxed);
        }
    });
    sessions
}
