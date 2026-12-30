use super::sleeping_frontend::SleepingFrontend;
use crate::engine::call::slot::CallId;
use crate::types::CallState;
use std::sync::atomic::Ordering::SeqCst;
use tokio_util::sync::CancellationToken;

/// One member can join and leave hundreds of times a second.
#[tokio::test]
async fn a_sleeping_frontend_holds_two_states_per_room_member_and_wakes_up_to_the_last() {
    let frontend = SleepingFrontend::new();
    let room = |state| {
        let events = &frontend.events;
        events.room_state(CallId(7), state, CancellationToken::new());
    };
    let join = |member: &str| room(CallState::RoomJoin(member.into()));
    let leave = |member: &str| room(CallState::RoomLeave(member.into()));

    room(CallState::Waiting);
    for _ in 0..10_000 {
        room(CallState::Connected);
        join("amara");
        leave("amara");
        join("björn");
        leave("björn");
    }
    join("björn");
    frontend.events.flush_invocations().await;

    assert_eq!(
        frontend.told(),
        [
            "7 Waiting",
            "7 Connected",
            "7 RoomJoin(\"amara\")",
            "7 RoomJoin(\"björn\")"
        ]
    );
    assert_eq!(frontend.unanswered.load(SeqCst), 4);

    frontend.wake_up().await;

    let mut later = frontend.told();
    later.sort();
    assert_eq!(
        later,
        [
            "7 Connected",
            "7 RoomJoin(\"björn\")",
            "7 RoomLeave(\"amara\")"
        ]
    );
    // Awake, it hears every state again.
    join("amara");
    frontend.events.flush_invocations().await;
    frontend.wake_up().await;
    leave("amara");
    frontend.events.flush_invocations().await;
    assert_eq!(
        frontend.told(),
        ["7 RoomJoin(\"amara\")", "7 RoomLeave(\"amara\")"]
    );
}

#[tokio::test]
async fn no_state_of_a_room_follows_its_end_and_the_next_room_starts_afresh() {
    let frontend = SleepingFrontend::new();
    let events = &frontend.events;
    let ended = CancellationToken::new();
    let member = || "amara".to_string();
    events.room_state(CallId(7), CallState::RoomJoin(member()), ended.clone());
    events.room_state(CallId(7), CallState::RoomLeave(member()), ended.clone());
    events.flush_invocations().await;
    assert_eq!(frontend.told(), ["7 RoomJoin(\"amara\")"]);

    ended.cancel();
    events.call_state(CallId(7), CallState::CallEnded(String::new(), false));
    let next = CancellationToken::new();
    events.room_state(CallId(8), CallState::RoomJoin(member()), next.clone());
    events.room_state(CallId(8), CallState::RoomLeave(member()), next);
    events.flush_invocations().await;

    assert_eq!(
        frontend.told(),
        ["7 CallEnded(\"\", false)", "8 RoomJoin(\"amara\")"]
    );
    frontend.wake_up().await;

    assert_eq!(frontend.told(), ["8 RoomLeave(\"amara\")"]);
}
