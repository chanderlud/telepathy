use super::coordinator::{Coordinator, admit, idle_port, start};
use crate::engine::frontend_events::FrontendEvents;
use crate::engine::tests::display;
use crate::engine::video::call::{CallVideo, session_video};
use crate::engine::video::platform::{Decoder, PlaybackConfig};
use crate::engine::video::{
    VIDEO_NEGOTIATION_TIMEOUT, VideoCodec, VideoControl, VideoEnvelope, VideoMessage,
    VideoRejectReason,
};
use crate::types::{
    VideoMediaFormat, VideoPhase, VideoSessionId, VideoSource, VideoTerminalReason,
    VideoUnavailable,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::time::{Instant, timeout};

#[tokio::test(flavor = "multi_thread")]
async fn peer_can_share_its_display_while_receiving_one() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let local = start(&mut video, call.peer, &mut call.control).await;
    assert_eq!(
        Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await,
        VideoControl::offer(local, display(1920, 1080))
    );

    let remote = VideoSessionId::new();
    let offer = VideoEnvelope::seal(VideoControl::offer(remote, display(1280, 720)));
    assert_eq!(
        video.receive(&offer).await,
        None,
        "playback preparation begins"
    );
    let deadline = video
        .admission
        .take()
        .expect("the remote offer is being prepared")
        .deadline;
    assert_eq!(
        admit(&mut video, remote, deadline).await,
        VideoControl::ready(remote)
    );

    let phases: Vec<_> = std::iter::from_fn(|| call.lifecycle.try_recv().ok())
        .map(|event| (event.role, event.phase))
        .collect();
    assert_eq!(
        phases,
        [
            (crate::types::VideoRole::Sender, VideoPhase::Offering),
            (crate::types::VideoRole::Receiver, VideoPhase::Starting)
        ]
    );
    drop(video);
    call.state.teardown().await;
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_same_offer_can_wait_for_the_preparation_in_progress() {
    let call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let session_id = VideoSessionId::new();
    let offer = |session_id, width, height| {
        VideoEnvelope::seal(VideoControl::offer(session_id, display(width, height)))
    };
    assert_eq!(video.receive(&offer(session_id, 1280, 720)).await, None);

    assert_eq!(video.receive(&offer(session_id, 1280, 720)).await, None);
    let refused = VideoRejectReason::SessionUnavailable;
    let other = VideoSessionId::new();
    assert_eq!(
        video.receive(&offer(other, 1280, 720)).await,
        Some(VideoControl::reject(other, refused))
    );
    assert_eq!(
        video.receive(&offer(session_id, 640, 360)).await,
        Some(VideoControl::reject(session_id, refused))
    );

    assert!(video.admission.is_some());
    drop(video);
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_offer_that_cannot_be_played_is_rejected_with_the_reason() {
    let call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let hevc = VideoMediaFormat::MpegTs(VideoCodec::Hevc);
    let playback = PlaybackConfig::new(Decoder::H264, 1280, 720);
    let later = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
    for (prepared, deadline, reason) in [
        (
            Err(VideoUnavailable::FormatUnavailable(hevc)),
            later,
            VideoRejectReason::UnsupportedCodec,
        ),
        (
            Err(VideoUnavailable::SourceUnavailable(VideoSource::Display)),
            later,
            VideoRejectReason::UnsupportedSource,
        ),
        (
            Err(VideoUnavailable::RuntimeUnavailable),
            later,
            VideoRejectReason::SessionUnavailable,
        ),
        // The peer has given up on an offer whose preparation took this long.
        (
            Ok(playback),
            Instant::now(),
            VideoRejectReason::SessionUnavailable,
        ),
    ] {
        let session_id = VideoSessionId::new();
        assert_eq!(
            video
                .finish_admission(session_id, display(1280, 720), deadline, prepared)
                .await,
            VideoControl::reject(session_id, reason)
        );
    }
    drop(video);
    call.close().await;
}

/// A peer can offer and stop shares faster than the frontend takes their events.
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_that_keeps_offering_shares_fills_no_queue_behind_a_stalled_frontend() {
    let call = Coordinator::connect().await;
    let delivered = Arc::new(AtomicUsize::new(0));
    let answers = Arc::new(Semaphore::new(0));
    let frontend = FrontendEvents::new({
        let (delivered, answers) = (Arc::clone(&delivered), Arc::clone(&answers));
        Arc::new(move |_| {
            delivered.fetch_add(1, Relaxed);
            let answers = Arc::clone(&answers);
            Box::pin(async move {
                answers.acquire().await.unwrap().forget();
                Ok(())
            })
        })
    });
    let sessions = Arc::new(session_video(&frontend, call.peer));
    let mut video = CallVideo::new(&sessions, &call.config, &call.local, idle_port());
    let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
    let mut offer_and_stop = async || {
        let session_id = VideoSessionId::new();
        let answer = admit(&mut video, session_id, deadline).await;
        let stop = VideoControl::stop(session_id, VideoTerminalReason::Stopped);
        video.receive(&VideoEnvelope::seal(stop)).await;
        sessions.stop_all(VideoTerminalReason::Stopped).await;
        answer.message()
    };
    let refused = VideoMessage::Reject(VideoRejectReason::SessionUnavailable);

    assert_eq!(offer_and_stop().await, VideoMessage::Ready);
    for _ in 0..500 {
        offer_and_stop().await;
    }
    assert_eq!(offer_and_stop().await, refused);

    answers.add_permits(Semaphore::MAX_PERMITS);
    timeout(Duration::from_secs(5), async {
        while offer_and_stop().await == refused {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("shares are admitted again once the frontend has caught up");
    let delivered = delivered.load(Relaxed);
    assert!(delivered < 100, "{delivered} events were waiting");
    drop(offer_and_stop);
    drop(video);
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_offer_of_an_impossible_size_is_rejected_before_any_preparation() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let session_id = VideoSessionId::new();
    let offer = VideoEnvelope::seal(VideoControl::offer(session_id, display(0, 720)));

    assert_eq!(
        video.receive(&offer).await,
        Some(VideoControl::reject(
            session_id,
            VideoRejectReason::InvalidDescriptor
        ))
    );
    assert!(video.admission.is_none());
    assert!(call.lifecycle.try_recv().is_err(), "no session began");
    drop(video);
    call.close().await;
}

/// The peer repeats its offer, for example because it did not read the answer.
#[tokio::test(flavor = "multi_thread")]
async fn an_offer_repeated_after_its_admission_is_answered_as_ready_again() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let session_id = VideoSessionId::new();
    let deadline = Instant::now() + VIDEO_NEGOTIATION_TIMEOUT;
    assert_eq!(
        admit(&mut video, session_id, deadline).await,
        VideoControl::ready(session_id)
    );

    let again = VideoEnvelope::seal(VideoControl::offer(session_id, display(1280, 720)));
    assert_eq!(
        video.receive(&again).await,
        Some(VideoControl::ready(session_id))
    );

    assert!(video.admission.is_none(), "playback is prepared once");
    let phases: Vec<_> = std::iter::from_fn(|| call.lifecycle.try_recv().ok())
        .map(|event| event.phase)
        .collect();
    assert_eq!(phases, [VideoPhase::Starting]);
    drop(video);
    call.state.teardown().await;
    call.close().await;
}
