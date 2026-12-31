use super::coordinator::{Coordinator, idle_port, newer_envelope, recording, start, terminal};
use crate::engine::call::port::VideoCommand;
use crate::engine::tests::display;
use crate::engine::video::call::{CallVideo, VideoAction};
use crate::engine::video::{VideoControl, VideoEnvelope, VideoRejectReason};
use crate::types::{
    VideoPhase, VideoSessionId, VideoStartOutcome, VideoStopOutcome, VideoTerminalReason,
};
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::time::{Instant, timeout};

#[tokio::test(flavor = "multi_thread")]
async fn unanswered_offer_expires_and_tells_the_peer() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let session_id = start(&mut video, call.peer, &mut call.control).await;
    Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await;
    let unknown = VideoSessionId::new();
    let rejection = VideoEnvelope::seal(VideoControl::reject(
        unknown,
        VideoRejectReason::SessionUnavailable,
    ));
    assert_eq!(video.receive(&rejection).await, None);
    assert!(
        video
            .offers
            .as_ref()
            .is_some_and(|offer| offer.session_id == session_id),
        "an unknown session must not take the live pending offer"
    );
    video.offers.as_mut().unwrap().deadline = Instant::now();

    let action = timeout(Duration::from_secs(2), video.next_action())
        .await
        .unwrap();
    assert!(matches!(action, VideoAction::Expire(expired) if expired == session_id));
    video
        .apply(action, call.peer, &mut call.control)
        .await
        .unwrap();

    assert_eq!(
        Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await,
        VideoControl::stop(session_id, VideoTerminalReason::Failed)
    );
    assert!(video.offers.is_none(), "an offer expires once");
    let ended = terminal(&mut call.lifecycle, session_id).await;
    assert_eq!(ended.terminal_reason, Some(VideoTerminalReason::Failed));
    drop(video);
    call.close().await;
}

/// An offer that is kept after its end would expire a second time.
#[tokio::test(flavor = "multi_thread")]
async fn every_end_of_a_local_offer_forgets_it() {
    type Answer = fn(VideoSessionId) -> VideoEnvelope;
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let answers: [(Answer, VideoTerminalReason); 3] = [
        (
            |session_id| {
                let unsupported = VideoRejectReason::UnsupportedCodec;
                VideoEnvelope::seal(VideoControl::reject(session_id, unsupported))
            },
            VideoTerminalReason::Rejected,
        ),
        (
            |session_id| {
                let stopped = VideoTerminalReason::Stopped;
                VideoEnvelope::seal(VideoControl::stop(session_id, stopped))
            },
            VideoTerminalReason::Stopped,
        ),
        (
            |session_id| newer_envelope(VideoControl::ready(session_id)),
            VideoTerminalReason::Failed,
        ),
    ];
    for (answer, reason) in answers {
        let session_id = start(&mut video, call.peer, &mut call.control).await;
        assert!(video.offers.is_some());

        video.receive(&answer(session_id)).await;

        assert!(video.offers.is_none(), "{reason:?}");
        let ended = terminal(&mut call.lifecycle, session_id).await;
        assert_eq!(ended.terminal_reason, Some(reason));
    }

    let session_id = start(&mut video, call.peer, &mut call.control).await;
    let (result, outcome) = oneshot::channel();
    let stop = VideoCommand::Stop { session_id, result };
    video
        .handle_command(call.peer, &mut call.control, stop)
        .await
        .unwrap();
    assert_eq!(outcome.await.unwrap(), VideoStopOutcome::Stopped);
    assert!(video.offers.is_none());
    drop(video);
    call.close().await;
}

/// The user gave the request up before the call took it up, so nothing is offered.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_nobody_waits_for_offers_nothing() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let (result, outcome) = oneshot::channel();
    drop(outcome);
    let abandoned = VideoCommand::Start {
        config: recording(),
        descriptor: display(1920, 1080),
        result,
    };
    video
        .handle_command(call.peer, &mut call.control, abandoned)
        .await
        .unwrap();
    assert!(call.lifecycle.try_recv().is_err(), "no session began");

    let session_id = start(&mut video, call.peer, &mut call.control).await;
    assert_eq!(
        Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await,
        VideoControl::offer(session_id, display(1920, 1080)),
        "the peer's first control is the offer of the share the user waits for"
    );
    drop(video);
    call.state.teardown().await;
    call.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_share_of_the_display_is_refused_while_the_first_is_offered() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    start(&mut video, call.peer, &mut call.control).await;

    let (result, outcome) = oneshot::channel();
    let second = VideoCommand::Start {
        config: recording(),
        descriptor: display(1920, 1080),
        result,
    };
    video
        .handle_command(call.peer, &mut call.control, second)
        .await
        .unwrap();

    assert_eq!(outcome.await.unwrap(), VideoStartOutcome::AlreadyActive);
    let phases: Vec<_> = std::iter::from_fn(|| call.lifecycle.try_recv().ok())
        .map(|event| event.phase)
        .collect();
    assert_eq!(phases, [VideoPhase::Offering]);
    drop(video);
    call.state.teardown().await;
    call.close().await;
}

/// The control stream is gone when the offer is to be written. The user hears that the
/// share failed, and its session ends.
#[tokio::test(flavor = "multi_thread")]
async fn a_share_whose_offer_cannot_be_sent_fails_and_ends_its_session() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    call.local.close(0u32.into(), b"network lost");

    let (result, outcome) = oneshot::channel();
    let start = VideoCommand::Start {
        config: recording(),
        descriptor: display(1920, 1080),
        result,
    };
    let sent = video
        .handle_command(call.peer, &mut call.control, start)
        .await;

    assert!(
        sent.is_err(),
        "the call hears that its control stream failed"
    );
    assert_eq!(
        outcome.await.unwrap(),
        VideoStartOutcome::Failed(VideoTerminalReason::Failed)
    );
    let offering = call.lifecycle.recv().await.unwrap();
    assert_eq!(offering.phase, VideoPhase::Offering);
    assert_eq!(
        terminal(&mut call.lifecycle, offering.identity.session_id)
            .await
            .terminal_reason,
        Some(VideoTerminalReason::Failed)
    );
    drop(video);
    call.close().await;
}

/// The user gives the request up while its offer is being made. The peer may read the
/// offer, so it reads the end of the share as well.
#[tokio::test(flavor = "multi_thread")]
async fn a_share_given_up_while_it_is_offered_is_withdrawn() {
    let mut call = Coordinator::connect().await;
    let mut video = CallVideo::new(&call.state.video, &call.config, &call.local, idle_port());
    let (result, outcome) = oneshot::channel();
    let start = VideoCommand::Start {
        config: recording(),
        descriptor: display(1920, 1080),
        result,
    };
    {
        // The offer waits for the sessions, which gives the user time to leave.
        let sessions = call.state.video.sessions.lock().await;
        let mut starting = Box::pin(video.handle_command(call.peer, &mut call.control, start));
        assert!(futures_util::poll!(&mut starting).is_pending());
        drop(outcome);
        drop(sessions);
        starting.await.unwrap();
    }

    let offer = Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await;
    let session_id = offer.session_id();
    assert_eq!(offer, VideoControl::offer(session_id, display(1920, 1080)));
    assert_eq!(
        Coordinator::peer_receives(&call.remote, &mut call.peer_reads).await,
        VideoControl::stop(session_id, VideoTerminalReason::Stopped)
    );
    assert_eq!(
        terminal(&mut call.lifecycle, session_id)
            .await
            .terminal_reason,
        Some(VideoTerminalReason::Stopped)
    );
    drop(video);
    call.close().await;
}
