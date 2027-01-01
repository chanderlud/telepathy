mod room;
mod studio;

use room::Room;
pub(in crate::engine::room) use room::{Member, handle};
pub(in crate::engine::room) use studio::Studio;

use crate::engine::room::timeout;
use crate::engine::session::messages::{GoodbyeReason, RoomControl, RoomJoinAdmission};
use crate::types::CallState;
use iroh::endpoint::VarInt;
use std::sync::atomic::Ordering::Relaxed;
use tokio::sync::{mpsc::unbounded_channel, oneshot};
use tokio_util::sync::CancellationToken;

use crate::engine::call::slot::CallSlotState;
use iroh::endpoint::ConnectionError;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

pub(in crate::engine::room) async fn wait_until(what: &str, done: impl Fn() -> bool) {
    let waiting = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let waited = timeout(Duration::from_secs(5), waiting).await;
    waited.unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

/// Waits without giving any task of the test a turn.
fn settles(what: &str, done: impl Fn() -> bool) {
    let patience = std::time::Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(std::time::Instant::now() < patience, "{what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

async fn goodbye(mut controls: UnboundedReceiver<RoomControl>) -> GoodbyeReason {
    let control = timeout(Duration::from_secs(5), controls.recv()).await;
    let RoomControl::Goodbye(reason) = control.unwrap().unwrap();
    reason
}

fn joined(member: &Member) -> String {
    format!("RoomJoin(\"{}\")", member.id)
}

fn left(member: &Member) -> String {
    format!("RoomLeave(\"{}\")", member.id)
}

/// The handshake gave up before the controller could tell it of the admission.
#[tokio::test]
async fn an_admission_that_nobody_takes_leaves_the_room_as_it_was() {
    let [first, mut second, mut third] = [
        Member::new().await,
        Member::new().await,
        Member::new().await,
    ];
    // The three connections belong to one member.
    (second.id, third.id) = (first.id, first.id);
    second.session = Arc::clone(&first.session);
    third.session = Arc::clone(&first.session);
    let members = [first];
    let studio = Studio::default();
    let room = Room::open(&studio, &members).await;
    let [first] = &members;
    let give_up = async |member: &Member| {
        room.send_join(member, unbounded_channel().0, oneshot::channel().0)
            .await;
        let closed = timeout(Duration::from_secs(5), member.theirs.closed()).await;
        let Ok(ConnectionError::ApplicationClosed(close)) = closed else {
            panic!("the room closes the connection: {closed:?}");
        };
        assert_eq!(close.reason.as_ref(), b"admission canceled");
    };

    let member_states = || {
        let mut states = room.heard();
        states.retain(|state| state.starts_with("Room"));
        states
    };

    // No connection of the member is in the room yet, and the frontend hears of none.
    give_up(first).await;
    room.handle.events.flush_invocations().await;
    assert_eq!(room.heard(), ["Waiting"]);
    wait_until("the speaker to close", || {
        studio.speakers_in_use.load(Relaxed) == 0
    })
    .await;
    room.leave(first).await;
    // One is, and stays when a newer one is not admitted.
    room.join(&second).await.admitted().await;
    give_up(&third).await;
    room.leave(&third).await;
    // The answer to a second join on a connection shows that the room got this far.
    room.join(&second).await.refused().await;
    room.handle.events.flush_invocations().await;
    assert_eq!(member_states(), [joined(first)]);
    assert!(second.theirs.close_reason().is_none());

    room.leave(&second).await;
    wait_until("the member to leave", || member_states().len() == 2).await;
    assert_eq!(member_states(), [joined(first), left(first)]);
    room.handle.end_call().await;
}

#[tokio::test]
async fn a_speaker_that_fails_ends_the_room_for_every_member() {
    let members = [
        Member::new().await,
        Member::new().await,
        Member::new().await,
    ];
    // The room tells its members in a random order, so one round proves little.
    for _ in 0..10 {
        let studio = Studio::default();
        let room = Room::open(&studio, &members).await;
        let first = room.join(&members[0]).await.admitted().await;
        // This member's handshake is over, and its leave is still on its way.
        drop(room.join(&members[1]).await.admitted().await);
        let third = room.join(&members[2]).await.admitted().await;

        studio.unplug_speaker(1);

        room.ended_with("Speaker error").await;
        for controls in [first, third] {
            assert_eq!(goodbye(controls).await, GoodbyeReason::AudioDeviceError);
        }
        assert_eq!(studio.speakers_in_use.load(Relaxed), 0);
    }
}

#[tokio::test]
async fn a_member_whose_speaker_cannot_open_ends_the_room_for_the_others() {
    let members = [
        Member::new().await,
        Member::new().await,
        Member::new().await,
        Member::new().await,
    ];
    // The room tells its members in a random order, so one round proves little.
    for _ in 0..10 {
        let studio = Studio::default();
        let room = Room::open(&studio, &members).await;
        let first = room.join(&members[0]).await.admitted().await;
        drop(room.join(&members[1]).await.admitted().await);
        let third = room.join(&members[2]).await.admitted().await;

        studio.speaker_missing.store(true, Relaxed);
        room.join(&members[3]).await.refused().await;

        room.ended_with("Audio device error").await;
        for controls in [first, third] {
            assert_eq!(goodbye(controls).await, GoodbyeReason::AudioDeviceError);
        }
        assert!(!room.heard().contains(&joined(&members[3])));
    }
}

/// The room hears of the failure once it has given the speaker up.
#[tokio::test]
async fn a_speaker_that_fails_while_its_member_leaves_keeps_the_room_open() {
    let studio = Studio::default();
    let members = [Member::new().await, Member::new().await];
    let room = Room::open_with(&studio, &members, {
        let studio = studio.clone();
        move |state| {
            if matches!(state, CallState::RoomLeave(_)) {
                studio.unplug_speaker(0);
            }
        }
    })
    .await;
    room.join(&members[0]).await.admitted().await;
    let stays = room.join(&members[1]).await.admitted().await;

    room.leave(&members[0]).await;
    wait_until("the member to leave", || room.heard().len() == 5).await;
    // A second join on the connection is answered once the failure has been handled.
    room.join(&members[1]).await.refused().await;

    assert!(!room.is_over());
    assert_eq!(room.heard()[4], left(&members[0]));
    assert!(stays.is_empty() && !stays.is_closed());
    room.handle.end_call().await;
}

#[tokio::test]
async fn a_join_on_an_outdated_session_opens_no_speaker() {
    let studio = Studio::default();
    let members = [Member::new().await];
    let room = Room::open(&studio, &members).await;
    let mut outdated = Member::new().await;
    outdated.id = members[0].id;

    room.join(&outdated).await.refused().await;
    room.join(&members[0]).await.admitted().await;

    assert_eq!(studio.speakers.lock().unwrap().len(), 1);
    room.handle.end_call().await;
}

#[tokio::test]
async fn a_newer_connection_of_a_member_replaces_the_earlier_one() {
    let studio = Studio::default();
    let members = [Member::new().await];
    let room = Room::open(&studio, &members).await;
    let [earlier] = &members;
    let mut newer = Member::new().await;
    newer.id = earlier.id;
    newer.session = Arc::clone(&earlier.session);
    room.join(earlier).await.admitted().await;

    room.join(&newer).await.admitted().await;

    let closed = timeout(Duration::from_secs(5), earlier.theirs.closed()).await;
    let Ok(ConnectionError::ApplicationClosed(close)) = closed else {
        panic!("the room keeps the earlier connection: {closed:?}");
    };
    assert_eq!(close.reason.as_ref(), b"replaced");
    assert!(newer.theirs.close_reason().is_none());
    room.leave(earlier).await;
    room.leave(&newer).await;
    room.leave(&newer).await;
    // The answer shows that the room has seen every leave.
    room.join(&newer).await.admitted().await;
    assert_eq!(studio.speakers_in_use.load(Relaxed), 1);
    room.handle.events.flush_invocations().await;
    let mut heard = room.heard();
    heard.retain(|state| *state == left(&newer));
    assert_eq!(heard.len(), 1, "the member left once");
    room.handle.end_call().await;
}

#[tokio::test]
async fn a_member_whose_connection_breaks_gives_its_speaker_up_and_can_return() {
    let studio = Studio::default();
    let mut members = vec![Member::new().await, Member::new().await];
    let room = Room::open(&studio, &members).await;
    room.join(&members[0]).await.admitted().await;
    let stays = room.join(&members[1]).await.admitted().await;

    members[0].theirs.close(VarInt::from_u32(0), b"offline");
    let speakers = || studio.speakers_in_use.load(Relaxed);
    wait_until("its speaker to close", || speakers() == 1).await;
    // It is back before its old session has reported its leave.
    let mut returned = Member::new().await;
    returned.id = members[0].id;
    returned.session = Arc::clone(&members[0].session);
    room.join(&returned).await.admitted().await;
    room.leave(&members[0]).await;
    returned.theirs.close(VarInt::from_u32(0), b"offline");
    wait_until("its next speaker to close", || speakers() == 1).await;
    room.leave(&returned).await;
    wait_until("the member to leave", || {
        room.heard().contains(&left(&returned))
    })
    .await;

    assert_eq!(
        room.heard(),
        [
            "Waiting",
            "Connected",
            &joined(&returned),
            &joined(&members[1]),
            &joined(&returned),
            &left(&returned)
        ]
    );
    assert!(stays.is_empty() && !stays.is_closed());
    members.push(returned);
    room.handle.end_call().await;
}

/// The speaker waits for the device selection, as it would for a driver that is slow.
#[tokio::test]
async fn a_member_leaves_the_room_while_the_speaker_of_another_opens() {
    let members = [Member::new().await, Member::new().await];
    let room = Room::open(&Studio::default(), &members).await;
    room.join(&members[0]).await.admitted().await;
    let selecting_a_speaker = room.handle.audio.output_device.lock().await;
    let opening = room.join(&members[1]).await;

    room.leave(&members[0]).await;
    let has_left = || room.heard().contains(&left(&members[0]));
    wait_until("the member to leave", has_left).await;

    assert!(!room.heard().contains(&joined(&members[1])));
    drop(selecting_a_speaker);
    opening.admitted().await;
    room.handle.end_call().await;
}

#[tokio::test]
async fn a_member_that_leaves_while_its_speaker_opens_is_refused_at_once() {
    let studio = Studio::default();
    let members = [Member::new().await];
    let room = Room::open(&studio, &members).await;
    let selecting_a_speaker = room.handle.audio.output_device.lock().await;
    let opening = room.join(&members[0]).await;

    // The member's next join is there before the room has dropped the first leg, which
    // must leave the next one its entry.
    room.queue_leave(&members[0]);
    let next = room.queue_join(&members[0]);
    opening.refused().await;
    room.leave(&members[0]).await;
    next.refused().await;

    drop(selecting_a_speaker);
    room.join(&members[0]).await.admitted().await;
    assert_eq!(studio.speakers.lock().unwrap().len(), 1);
    room.handle.events.flush_invocations().await;
    let mut heard = room.heard();
    heard.retain(|state| state.starts_with("Room"));
    assert_eq!(heard, [joined(&members[0])]);
    room.handle.end_call().await;
}

/// The speaker is open and the controller has not taken it yet when the member leaves
/// and joins again on its connection. The controller gets no turn in between, or one
/// turn, in which it can admit the first leg. The test runs on one thread, so that the
/// controller has a turn only where the test awaits.
#[tokio::test]
async fn a_member_that_leaves_once_its_speaker_has_opened_is_not_left_in_the_room() {
    for turns_before_the_leave in [0, 1] {
        let studio = Studio::default();
        let members = [Member::new().await];
        let [member] = &members;
        let room = Room::open(&studio, &members).await;
        let earlier_stream = room.earlier_stream(member).await;
        let first = room.queue_join(member);
        // The answer shows that the controller has asked for the first leg's speaker.
        room.join(member).await.refused().await;

        drop(earlier_stream);
        settles("the member's speaker to open", || {
            studio.speakers_open() == (2, 1)
        });
        for _ in 0..turns_before_the_leave {
            tokio::task::yield_now().await;
        }
        room.queue_leave(member);
        let second = room.queue_join(member);

        let first = timeout(Duration::from_secs(5), first.admission).await;
        let first_was_admitted = first.unwrap() == Ok(RoomJoinAdmission::Admitted);
        let _stays = second.admitted().await;
        room.handle.events.flush_invocations().await;
        let heard = room.heard();
        let count = |state: String| heard.iter().filter(|heard| **heard == state).count();
        let (joins, leaves) = (count(joined(member)), count(left(member)));
        assert_eq!(joins, leaves + 1, "{heard:?}");
        assert_eq!(joins, 1 + usize::from(first_was_admitted), "{heard:?}");
        if turns_before_the_leave == 0 {
            assert!(
                !first_was_admitted,
                "the room took the speaker of a leg that left"
            );
        }
        assert_eq!(studio.speakers.lock().unwrap().len(), 3);
        wait_until("the first speaker to close", || {
            studio.speakers_in_use.load(Relaxed) == 1
        })
        .await;
        room.handle.end_call().await;
    }
}

#[tokio::test]
async fn a_second_join_on_a_connection_whose_speaker_opens_is_refused() {
    let studio = Studio::default();
    let members = [Member::new().await];
    let room = Room::open(&studio, &members).await;
    let selecting_a_speaker = room.handle.audio.output_device.lock().await;
    let opening = room.join(&members[0]).await;

    room.join(&members[0]).await.refused().await;

    drop(selecting_a_speaker);
    opening.admitted().await;
    assert_eq!(studio.speakers.lock().unwrap().len(), 1);
    room.handle.end_call().await;
}

#[tokio::test]
async fn a_room_ends_while_a_speaker_still_waits_to_open() {
    for hang_up in [true, false] {
        let members = [Member::new().await, Member::new().await];
        let room = Room::open(&Studio::default(), &members).await;
        let selecting_a_speaker = room.handle.audio.output_device.lock().await;
        let first = room.join(&members[0]).await;
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        let second = room.join(&members[1]).await;

        if hang_up {
            room.handle.end_call().await;
        } else {
            room.operation.cancel();
        }

        first.refused().await;
        second.refused().await;
        wait_until("the room to end", || room.is_over()).await;
        room.handle.events.flush_invocations().await;
        assert_eq!(room.heard()[0], "Waiting");
        assert!(!room.heard().contains(&"Connected".to_string()));
        drop(selecting_a_speaker);
    }
}

#[tokio::test]
async fn a_driver_that_panics_on_a_speaker_ends_the_room() {
    let studio = Studio::default();
    let members = [Member::new().await, Member::new().await];
    let room = Room::open(&studio, &members).await;
    room.join(&members[0]).await.admitted().await;

    studio.speaker_panics.store(true, Relaxed);
    drop(room.join(&members[1]).await);

    room.ended_with("The call ended unexpectedly").await;
    assert_eq!(studio.speakers_in_use.load(Relaxed), 0);
    assert_eq!(room.handle.current_room_generation().await, None);
}

#[tokio::test]
async fn a_driver_that_panics_on_the_microphone_ends_the_join() {
    let studio = Studio::default();
    studio.microphone_panics.store(true, Relaxed);
    let states = Arc::default();
    let handle = handle(&studio, &states, |_| {});
    let operation = CancellationToken::new();
    let heard = || states.lock().unwrap().clone();

    let joined = handle.room_joins.join(vec![], &operation).await.unwrap();
    assert!(joined.is_some());
    assert_eq!(handle.call_slot.current(), CallSlotState::Idle);
    handle.events.flush_invocations().await;
    let ended = CallState::CallEnded("The call ended unexpectedly".into(), false);
    assert_eq!(heard(), [format!("{ended:?}")]);

    studio.microphone_panics.store(false, Relaxed);
    let joined = handle.room_joins.join(vec![], &operation).await.unwrap();
    assert!(joined.is_some());
    wait_until("the next room to open", || heard().len() == 2).await;
    assert_eq!(heard()[1], "Waiting");
    handle.end_call().await;
}

#[tokio::test]
async fn a_speaker_switch_rolls_back_every_leg_on_a_driver_callback() {
    let members = [Member::new().await, Member::new().await];
    let studio = Studio::default();
    let room = Room::open(&studio, &members).await;
    let first = room.join(&members[0]).await.admitted().await;
    let second = room.join(&members[1]).await.admitted().await;
    *studio.unplug_on_open.lock().unwrap() = Some(3);
    let switch = || room.handle.set_output_device(Some("headphones".into()));

    let failure = switch().await.unwrap_err();
    assert!(failure.to_string().contains("unplugged"), "{failure}");
    room.handle.devices.streams_closed().await;
    assert_eq!(studio.speakers_open(), (4, 2));
    assert!(room.handle.audio.output_device.lock().await.is_none());

    switch().await.unwrap();
    room.handle.devices.streams_closed().await;
    assert_eq!(studio.speakers_open(), (6, 2));
    for retired in 0..4 {
        studio.unplug_speaker(retired);
    }
    assert!(first.is_empty() && second.is_empty());
    studio.unplug_speaker(5);
    room.ended_with("Speaker error").await;
    for controls in [first, second] {
        assert_eq!(goodbye(controls).await, GoodbyeReason::AudioDeviceError);
    }
    assert_eq!(studio.speakers_open(), (6, 0));
}
