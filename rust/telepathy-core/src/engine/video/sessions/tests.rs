use super::{OfferAdmission, VideoLaunch, VideoSessions, VideoWorkerStartup};
use crate::engine::session::SessionState;
use crate::engine::video::call::tests::display;
use crate::engine::video::{
    MAX_VIDEO_DIMENSION, VideoLifecycleEvent, VideoMessage, VideoPhase, VideoRole, VideoSessionId,
    VideoTerminalReason,
};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

const PEER: &str = "c3f1a9e2-desktop-studio";

fn sessions() -> (
    Arc<VideoSessions>,
    mpsc::UnboundedReceiver<VideoLifecycleEvent>,
) {
    let (events, observed) = mpsc::unbounded_channel();
    (Arc::new(VideoSessions::new(PEER.into(), events)), observed)
}

/// Reserves a local offer and accepts the peer's Ready, returning the sender launch.
async fn ready_sender(sessions: &VideoSessions) -> VideoLaunch {
    let offer = sessions
        .start_local(display(1280, 720))
        .await
        .expect("an idle source can be offered");
    sessions
        .ready(offer.session_id())
        .await
        .expect("matching ready starts the sender")
}

fn phases(events: &mut mpsc::UnboundedReceiver<VideoLifecycleEvent>) -> Vec<VideoPhase> {
    std::iter::from_fn(|| events.try_recv().ok())
        .map(|event| event.phase)
        .collect()
}

#[tokio::test]
async fn peer_receiving_a_display_share_can_offer_its_own() {
    let (sessions, mut events) = sessions();
    let remote = VideoSessionId::new();
    sessions
        .admit(remote, display(1920, 1080))
        .await
        .expect("an idle peer admits an incoming share");

    let offer = sessions.start_local(display(1920, 1080)).await;

    assert!(
        offer.is_some(),
        "receiving a share must not block sharing back"
    );
    assert_eq!(
        sessions
            .offer_admission(VideoSessionId::new(), display(1280, 720))
            .await,
        OfferAdmission::Unavailable,
        "a second incoming display share waits for the first to finish"
    );
    assert!(sessions.start_local(display(1280, 720)).await.is_none());
    assert_eq!(
        phases(&mut events),
        [VideoPhase::Starting, VideoPhase::Offering]
    );
}

#[tokio::test]
async fn crossed_display_offers_both_proceed() {
    let (local, _) = sessions();
    let (remote, _) = sessions();
    let local_offer = local.start_local(display(2560, 1440)).await.unwrap();
    let remote_offer = remote.start_local(display(1366, 768)).await.unwrap();

    let VideoMessage::Offer(remote_descriptor) = remote_offer.message() else {
        unreachable!()
    };
    let VideoMessage::Offer(local_descriptor) = local_offer.message() else {
        unreachable!()
    };
    assert!(
        local
            .admit(remote_offer.session_id(), remote_descriptor)
            .await
            .is_ok()
    );
    assert!(
        remote
            .admit(local_offer.session_id(), local_descriptor)
            .await
            .is_ok()
    );
    assert!(local.ready(local_offer.session_id()).await.is_some());
    assert!(remote.ready(remote_offer.session_id()).await.is_some());
}

#[tokio::test]
async fn repeated_offer_is_answered_again_while_conflicting_reuse_is_refused() {
    let (sessions, _) = sessions();
    let session_id = VideoSessionId::new();
    sessions
        .admit(session_id, display(1280, 720))
        .await
        .unwrap();

    assert_eq!(
        sessions
            .offer_admission(session_id, display(1280, 720))
            .await,
        OfferAdmission::Duplicate
    );
    assert_eq!(
        sessions
            .offer_admission(session_id, display(640, 360))
            .await,
        OfferAdmission::Unavailable
    );
    let local = sessions.start_local(display(1280, 720)).await.unwrap();
    assert_eq!(
        sessions
            .offer_admission(local.session_id(), display(1280, 720))
            .await,
        OfferAdmission::Unavailable,
        "a remote offer cannot reuse the identity of a local share"
    );
}

#[tokio::test]
async fn display_geometry_is_either_unspecified_or_a_bounded_pair() {
    let max = MAX_VIDEO_DIMENSION;
    for (width, height, valid) in [
        (0, 0, true),
        (1, 1, true),
        (max, max, true),
        (0, 1080, false),
        (1920, 0, false),
        (max + 1, 1080, false),
        (1920, max + 1, false),
    ] {
        let (sessions, _) = sessions();
        assert_eq!(display(width, height).is_valid(), valid);
        assert_eq!(
            sessions.start_local(display(width, height)).await.is_some(),
            valid,
            "local {width}x{height}"
        );
    }
}

#[tokio::test]
async fn rejection_and_expiry_only_end_an_unanswered_offer() {
    let (sessions, mut events) = sessions();
    let first = sessions.start_local(display(1920, 1080)).await.unwrap();
    let expired = sessions.expire_offer(first.session_id()).await.unwrap();
    assert_eq!(expired.terminal_reason, Some(VideoTerminalReason::Failed));

    let second = sessions.start_local(display(1920, 1080)).await.unwrap();
    assert!(sessions.expire_offer(first.session_id()).await.is_none());
    let launch = sessions.ready(second.session_id()).await.unwrap();
    assert!(sessions.expire_offer(second.session_id()).await.is_none());
    assert!(sessions.rejected(second.session_id()).await.is_none());
    assert!(
        sessions
            .install(&launch, async { VideoTerminalReason::Failed })
            .await
    );

    let ended = timeout(Duration::from_secs(2), async {
        loop {
            let event = events.recv().await.unwrap();
            if event.identity.session_id == second.session_id()
                && event.phase == VideoPhase::Terminal
            {
                return event;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(ended.terminal_reason, Some(VideoTerminalReason::Failed));
    assert!(sessions.start_local(display(1920, 1080)).await.is_some());
}

#[tokio::test]
async fn a_rejected_offer_ends_once_and_frees_its_source() {
    let (sessions, mut events) = sessions();
    let offer = sessions.start_local(display(1920, 1080)).await.unwrap();

    let rejected = sessions.rejected(offer.session_id()).await.unwrap();

    assert_eq!(
        rejected.terminal_reason,
        Some(VideoTerminalReason::Rejected)
    );
    assert!(sessions.rejected(offer.session_id()).await.is_none());
    assert!(
        sessions.ready(offer.session_id()).await.is_none(),
        "the peer cannot accept what it has rejected"
    );
    assert_eq!(
        phases(&mut events),
        [VideoPhase::Offering, VideoPhase::Terminal]
    );
    assert!(sessions.start_local(display(1920, 1080)).await.is_some());
}

/// A peer can send Ready again, or for a share that it offered itself.
#[tokio::test]
async fn ready_starts_only_an_unanswered_local_offer() {
    let (sessions, mut events) = sessions();
    let launch = ready_sender(&sessions).await;
    let incoming = VideoSessionId::new();
    sessions.admit(incoming, display(640, 360)).await.unwrap();
    phases(&mut events);

    assert!(sessions.ready(launch.session_id()).await.is_none());
    assert!(sessions.install(&launch, std::future::pending()).await);
    assert!(sessions.ready(launch.session_id()).await.is_none());
    assert!(sessions.ready(incoming).await.is_none());

    assert!(phases(&mut events).is_empty());
}

#[tokio::test]
async fn a_worker_that_failed_to_start_is_never_reported_as_active() {
    let (sessions, mut events) = sessions();
    let launch = ready_sender(&sessions).await;
    let (fail, failed) = oneshot::channel();
    let worker = async move { failed.await.unwrap() };
    assert!(sessions.install(&launch, worker).await);

    let startup = VideoWorkerStartup::Failed;
    assert!(sessions.complete_startup(&launch, startup).await.is_none());
    fail.send(VideoTerminalReason::Failed).unwrap();
    sessions.stop_all(VideoTerminalReason::Failed).await;

    assert_eq!(
        phases(&mut events),
        [
            VideoPhase::Offering,
            VideoPhase::Starting,
            VideoPhase::Terminal
        ]
    );
}

#[tokio::test]
async fn stale_worker_is_never_polled_and_cannot_adopt_a_reused_identity() {
    let (sessions, _) = sessions();
    let session_id = VideoSessionId::new();
    let stale = sessions
        .admit(session_id, display(1280, 720))
        .await
        .unwrap();
    sessions
        .stop(session_id, VideoTerminalReason::Stopped)
        .await
        .unwrap();
    // The peer reuses its identity for a fresh offer before the stale launch installs.
    let fresh = sessions
        .admit(session_id, display(1280, 720))
        .await
        .unwrap();
    let (started, observed) = oneshot::channel();

    assert!(
        !sessions
            .install(&stale, async move {
                started.send(()).unwrap();
                VideoTerminalReason::Failed
            })
            .await
    );
    assert!(
        observed.await.is_err(),
        "stale worker must be dropped unpolled"
    );
    assert!(
        sessions
            .complete_startup(&stale, VideoWorkerStartup::Ready)
            .await
            .is_none()
    );
    assert!(sessions.install(&fresh, std::future::pending()).await);
}

#[tokio::test]
async fn cancelling_the_first_stop_waiter_still_releases_the_session_after_join() {
    let (sessions, mut events) = sessions();
    let launch = ready_sender(&sessions).await;
    let (release, released) = oneshot::channel();
    assert!(
        sessions
            .install(&launch, async move {
                released.await.unwrap();
                VideoTerminalReason::Stopped
            })
            .await
    );
    let active = sessions
        .complete_startup(&launch, VideoWorkerStartup::Ready)
        .await
        .unwrap();
    let stop = tokio::spawn({
        let sessions = Arc::clone(&sessions);
        let session_id = launch.session_id();
        async move {
            sessions
                .stop(session_id, VideoTerminalReason::Stopped)
                .await
        }
    });
    launch.cancellation().cancelled().await;
    stop.abort();
    assert!(stop.await.unwrap_err().is_cancelled());
    assert!(
        sessions.start_local(launch.descriptor()).await.is_none(),
        "the source stays occupied until the worker joins"
    );

    release.send(()).unwrap();
    let late = timeout(
        Duration::from_secs(2),
        sessions.stop(launch.session_id(), VideoTerminalReason::Teardown),
    )
    .await
    .expect("the supervisor owns cleanup when the first waiter disappears");

    assert!(late.is_none());
    let observed: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert_eq!(
        observed.iter().map(|event| event.phase).collect::<Vec<_>>(),
        [
            VideoPhase::Offering,
            VideoPhase::Starting,
            VideoPhase::Active,
            VideoPhase::Terminal
        ]
    );
    assert!(
        observed
            .iter()
            .all(|event| event.identity == active.identity)
    );
    assert_eq!(
        observed[3].terminal_reason,
        Some(VideoTerminalReason::Stopped)
    );
    assert!(sessions.start_local(launch.descriptor()).await.is_some());
}

/// The peer stops its share and offers another before the player of the first one has
/// exited. The new offer waits for the place. It is not refused.
#[tokio::test]
async fn an_offer_that_follows_a_stop_waits_for_the_stopping_player() {
    let (sessions, _events) = sessions();
    let (old, new) = (VideoSessionId::new(), VideoSessionId::new());
    let descriptor = display(1280, 720);
    let launch = sessions.admit(old, descriptor).await.unwrap();
    let (release, released) = oneshot::channel::<()>();
    let player = async move {
        released.await.unwrap();
        VideoTerminalReason::Stopped
    };
    assert!(sessions.install(&launch, player).await);
    assert_eq!(
        sessions.offer_admission(new, descriptor).await,
        OfferAdmission::Unavailable,
        "a running share keeps its place"
    );

    let stopping = sessions.begin_stop(old, VideoTerminalReason::Stopped).await;
    let stopping = stopping.unwrap();
    assert!(stopping.is_first());
    let mut finished = std::pin::pin!(stopping.finished());
    assert!(futures_util::poll!(&mut finished).is_pending());
    let again = sessions.begin_stop(old, VideoTerminalReason::Failed).await;
    assert!(!again.unwrap().is_first());

    assert_eq!(
        sessions.offer_admission(new, descriptor).await,
        OfferAdmission::Open
    );
    assert_eq!(
        sessions.admit(new, descriptor).await.unwrap_err(),
        OfferAdmission::Unavailable,
        "two players never run for one source"
    );
    let mut vacated = std::pin::pin!(sessions.receiver_vacated(descriptor.source()));
    assert!(futures_util::poll!(&mut vacated).is_pending());
    release.send(()).unwrap();
    timeout(Duration::from_secs(2), vacated)
        .await
        .expect("the place is free once the player has exited");
    timeout(Duration::from_secs(2), finished)
        .await
        .expect("the stop is over once the player has exited");
    assert!(sessions.admit(new, descriptor).await.is_ok());
}

#[tokio::test]
async fn concurrent_stops_wait_for_one_join_and_emit_once() {
    let (sessions, mut events) = sessions();
    let launch = ready_sender(&sessions).await;
    let (release, released) = oneshot::channel();
    assert!(
        sessions
            .install(&launch, async move {
                released.await.unwrap();
                VideoTerminalReason::Stopped
            })
            .await
    );
    let first = tokio::spawn({
        let sessions = Arc::clone(&sessions);
        let session_id = launch.session_id();
        async move {
            sessions
                .stop(session_id, VideoTerminalReason::Stopped)
                .await
        }
    });
    launch.cancellation().cancelled().await;
    let second = sessions.stop_all(VideoTerminalReason::Teardown);
    tokio::pin!(second);
    assert!(futures_util::poll!(&mut second).is_pending());
    release.send(()).unwrap();

    let terminal = first.await.unwrap().unwrap();
    second.await;
    assert_eq!(terminal.terminal_reason, Some(VideoTerminalReason::Stopped));
    assert_eq!(
        phases(&mut events),
        [
            VideoPhase::Offering,
            VideoPhase::Starting,
            VideoPhase::Terminal
        ]
    );
}

#[tokio::test]
async fn session_teardown_joins_workers_in_both_directions() {
    let (events, mut observed) = mpsc::unbounded_channel();
    let state = Arc::new(SessionState::new(VideoSessions::new(PEER.into(), events)));
    let outgoing = ready_sender(&state.video).await;
    let incoming = state
        .video
        .admit(VideoSessionId::new(), display(1920, 1080))
        .await
        .unwrap();
    let (release_outgoing, outgoing_released) = oneshot::channel();
    let (release_incoming, incoming_released) = oneshot::channel();
    assert!(
        state
            .video
            .install(&outgoing, async move {
                outgoing_released.await.unwrap();
                VideoTerminalReason::Stopped
            })
            .await
    );
    assert!(
        state
            .video
            .install(&incoming, async move {
                incoming_released.await.unwrap();
                VideoTerminalReason::Stopped
            })
            .await
    );

    let teardown = tokio::spawn({
        let state = Arc::clone(&state);
        async move { state.teardown().await }
    });
    outgoing.cancellation().cancelled().await;
    incoming.cancellation().cancelled().await;
    release_outgoing.send(()).unwrap();
    tokio::task::yield_now().await;
    assert!(!teardown.is_finished(), "teardown waits for every worker");
    release_incoming.send(()).unwrap();
    timeout(Duration::from_secs(2), teardown)
        .await
        .expect("teardown finishes once both workers join")
        .unwrap();

    let terminals: Vec<_> = std::iter::from_fn(|| observed.try_recv().ok())
        .filter(|event| event.phase == VideoPhase::Terminal)
        .collect();
    assert_eq!(terminals.len(), 2);
    assert!(
        terminals
            .iter()
            .all(|event| event.terminal_reason == Some(VideoTerminalReason::Teardown))
    );
    let roles: Vec<_> = terminals.iter().map(|event| event.role).collect();
    assert!(roles.contains(&VideoRole::Sender) && roles.contains(&VideoRole::Receiver));
}
