use super::coordinator::recording;
use crate::engine::tests::display;
use crate::engine::video::call::prepare_video_start;
use crate::types::{VideoStartOutcome, VideoUnavailable};
use std::time::Duration;
use tokio::sync::mpsc::channel;
use tokio::sync::oneshot;
use tokio::time::timeout;

#[tokio::test]
async fn a_share_of_an_impossible_size_is_refused_before_it_is_offered() {
    let (commands, mut offered) = channel(1);
    let prepared = async { Ok((recording(), display(0, 1080))) };

    let outcome = timeout(
        Duration::from_secs(5),
        prepare_video_start(commands, prepared),
    )
    .await
    .expect("nothing is asked of the call");

    let unavailable = VideoUnavailable::ConfigurationUnavailable;
    assert_eq!(outcome, VideoStartOutcome::Unavailable(unavailable));
    assert!(offered.try_recv().is_err());
}

#[tokio::test]
async fn aborted_preparation_drops_the_probe_without_submitting_a_start() {
    let (prepared, preparing) = oneshot::channel();
    let (commands, mut receiver) = tokio::sync::mpsc::channel(1);
    let mut starting = Box::pin(prepare_video_start(commands.clone(), async {
        preparing.await.unwrap()
    }));
    assert!(futures_util::poll!(&mut starting).is_pending());
    drop(starting);
    assert!(prepared.is_closed());
    assert!(matches!(
        receiver.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
}

/// The call ends in the moment the capture has been probed.
#[tokio::test]
async fn a_start_whose_call_ends_as_its_preparation_finishes_finds_no_session() {
    let (commands, receiver) = channel(1);
    let prepared = async move {
        drop(receiver);
        Ok((recording(), display(1920, 1080)))
    };

    let outcome = timeout(
        Duration::from_secs(5),
        prepare_video_start(commands, prepared),
    )
    .await
    .expect("the start is answered");

    assert_eq!(outcome, VideoStartOutcome::NoSession);
}
