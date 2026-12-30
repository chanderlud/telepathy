use super::prompt;
use super::sleeping_frontend::SleepingFrontend;
use crate::engine::call::slot::CallId;
use crate::engine::frontend_events::Observation;
use crate::types::{CallState, ManagerState, SessionStatus};
use futures_util::FutureExt;
use iroh::SecretKey;
use std::pin::pin;
use std::sync::atomic::Ordering::SeqCst;
use tokio_util::sync::CancellationToken;

/// One contact can end dozens of sessions a second.
#[tokio::test]
async fn a_sleeping_frontend_holds_two_statuses_per_peer_and_wakes_up_to_the_last() {
    let frontend = SleepingFrontend::new();
    let events = &frontend.events;
    let [amara, bjorn] = [(); 2].map(|()| SecretKey::generate().public());
    for _ in 0..10_000 {
        events.session_status(SessionStatus::Inactive, amara);
        events.session_status(SessionStatus::Unknown, amara);
    }
    events.session_status(SessionStatus::Connecting, amara);
    events.session_status(SessionStatus::Inactive, bjorn);
    events.flush_invocations().await;

    assert_eq!(
        frontend.told(),
        [format!("{amara} Inactive"), format!("{bjorn} Inactive")]
    );
    assert_eq!(frontend.unanswered.load(SeqCst), 2);

    frontend.wake_up().await;

    assert_eq!(frontend.told(), [format!("{amara} Connecting")]);
}

/// The frontend must hear Connecting before a dial goes on, and can hear of a session
/// of the peer's own meanwhile.
#[tokio::test]
async fn a_status_that_a_dial_waits_for_neither_waits_nor_holds_back_later_ones() {
    let frontend = SleepingFrontend::new();
    let events = &frontend.events;
    let peer = SecretKey::generate().public();
    let connecting = || events.emit_and_wait(Observation::Session(SessionStatus::Connecting, peer));
    let first = connecting();
    events.session_status(SessionStatus::Inactive, peer);
    events.session_status(SessionStatus::Unknown, peer);
    let mut second = pin!(connecting());
    events.flush_invocations().await;

    assert_eq!(
        frontend.told(),
        [
            format!("{peer} Connecting"),
            format!("{peer} Inactive"),
            format!("{peer} Connecting")
        ],
        "the dial's status is newer than the one that waited"
    );
    assert!(second.as_mut().now_or_never().is_none());

    frontend.wake_up().await;

    assert!(frontend.told().is_empty());
    assert_eq!((first.await, second.await), (Ok(()), Ok(())));
}

#[tokio::test]
async fn a_status_stays_ahead_of_the_calls_and_prompts_after_it() {
    let frontend = SleepingFrontend::new();
    let events = &frontend.events;
    let peer = SecretKey::generate().public();
    let inactive = || events.session_status(SessionStatus::Inactive, peer);
    let connecting = || events.session_status(SessionStatus::Connecting, peer);
    let room = |state| events.room_state(CallId(2), state, CancellationToken::new());

    inactive();
    connecting();
    room(CallState::RoomJoin("amara".into()));
    room(CallState::RoomLeave("amara".into()));
    let _shown = events.incoming_call(prompt(3, peer));
    inactive();
    events.incoming_call_closed(CallId(3));
    connecting();
    events.call_state(CallId(4), CallState::Connected);
    inactive();
    events.flush_invocations().await;

    assert_eq!(
        frontend.told(),
        [
            format!("{peer} Inactive"),
            "2 RoomJoin(\"amara\")".to_string(),
            format!("{peer} Connecting"),
            "prompt 3".to_string(),
            format!("{peer} Inactive"),
            "closed 3".to_string(),
            format!("{peer} Connecting"),
            "4 Connected".to_string(),
        ]
    );
    // Four statuses are with the frontend. The last one waits for all of their answers.
    frontend.answer(1, 7).await;
    assert!(frontend.told().is_empty());
    frontend.wake_up().await;
    let mut later = frontend.told();
    later.sort();
    let mut expected = [
        format!("{peer} Inactive"),
        "2 RoomLeave(\"amara\")".to_string(),
    ];
    expected.sort();
    assert_eq!(later, expected);
}

/// The frontend forgets every status with the manager's Stopped.
#[tokio::test]
async fn no_status_of_a_manager_lifetime_follows_its_end() {
    let frontend = SleepingFrontend::new();
    let events = &frontend.events;
    let peer = SecretKey::generate().public();
    let gone = SecretKey::generate().public();
    for peer in [peer, gone] {
        events.session_status(SessionStatus::Inactive, peer);
        events.session_status(SessionStatus::Connecting, peer);
    }
    events.room_state(
        CallId(7),
        CallState::RoomJoin("amara".into()),
        CancellationToken::new(),
    );
    events.room_state(
        CallId(7),
        CallState::RoomLeave("amara".into()),
        CancellationToken::new(),
    );
    events.emit(ManagerState::Stopped);
    events.flush_invocations().await;
    assert_eq!(
        frontend.told(),
        [
            format!("{peer} Inactive"),
            format!("{gone} Inactive"),
            "7 RoomJoin(\"amara\")".to_string(),
            "Stopped".to_string()
        ]
    );
    // The next lifetime.
    events.session_status(SessionStatus::Unknown, peer);
    frontend.wake_up().await;

    let mut later = frontend.told();
    later.sort();
    let mut expected = [
        format!("{peer} Unknown"),
        "7 RoomLeave(\"amara\")".to_string(),
    ];
    expected.sort();
    assert_eq!(later, expected);
}
