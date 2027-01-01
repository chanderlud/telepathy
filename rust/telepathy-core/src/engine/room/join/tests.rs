use super::*;
use crate::engine::call::slot::{CallSlot, CallSlotState};
use crate::engine::directory::DirectoryHandle;
use crate::engine::room::RoomRegistry;
use crate::engine::room::controller::tests::{Member, Studio, handle, wait_until};
use futures_util::poll;
use std::pin::pin;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use tokio::task::yield_now;
use tokio::time::timeout;

#[tokio::test]
async fn a_new_room_drops_the_handles_of_finished_ones() {
    let handles = Mutex::default();
    let operation = CancellationToken::new();
    for _ in 0..25 {
        assert!(register_controller(&handles, &operation, async {}).await);
        yield_now().await;
    }
    let panicked = async { panic!("the controller failed") };
    assert!(register_controller(&handles, &operation, panicked).await);
    yield_now().await;
    let running = async { std::future::pending().await };
    assert!(register_controller(&handles, &operation, running).await);
    assert!(register_controller(&handles, &operation, async {}).await);

    assert_eq!(
        handles.lock().await.len(),
        2,
        "the running room keeps its handle for shutdown"
    );
}

#[tokio::test]
async fn shutdown_while_waiting_for_registration_leaves_release_to_caller() {
    // The registration finds the lock free and its operation cancelled at once, in
    // either order.
    for _ in 0..20 {
        let handles = Mutex::default();
        let drain = handles.lock().await;
        let slot = CallSlot::default();
        let rooms = RoomRegistry::new(&slot);
        let operation = CancellationToken::new();
        let join = rooms.begin_join(&[], &operation).unwrap();
        let cancel = join.cancellation();
        let mut registration = pin!(register_controller(&handles, &cancel, async {}));
        assert!(poll!(registration.as_mut()).is_pending());

        rooms.cancel_unpublished();
        assert!(drain.is_empty());
        drop(drain);
        assert!(!registration.await);
        assert!(handles.lock().await.is_empty());
        drop(join);
        let retry = rooms.begin_join(&[], &operation).unwrap();
        assert!(slot.is_current(retry.owner()));
    }
}

#[tokio::test]
async fn a_controller_that_panicked_does_not_hold_up_the_shutdown() {
    let handle = handle(&Studio::default(), &Arc::default(), |_| {});
    let joins = &handle.room_joins;
    let operation = CancellationToken::new();
    let panicked = async { panic!("the controller failed") };
    assert!(register_controller(&joins.controllers, &operation, panicked).await);
    assert!(register_controller(&joins.controllers, &operation, yield_now()).await);

    let joined = timeout(Duration::from_secs(5), joins.join_controllers()).await;

    joined.expect("shutdown waits for a controller that is gone");
    assert!(joins.controllers.lock().await.is_empty());
}

/// Cancels the join after each of its first steps, before and after the controller has
/// seen that step, and once the microphone has opened and the room is published. With
/// noise suppression the join does not wait for the microphone's rate, so its first
/// steps reach the controller.
#[tokio::test]
async fn a_join_cancelled_at_any_step_releases_the_slot_and_the_microphone() {
    let member = Member::new().await;
    for round in 0..160 {
        let (steps, controller_runs) = (1 + round % 4, round % 8 < 4);
        let studio = Studio::default();
        let states = Arc::default();
        let handle = handle(&studio, &states, |_| {});
        handle.set_denoise(round < 80);
        // It never answers, which holds the join while it tells the members.
        let (directory, _task) =
            DirectoryHandle::new(handle.call_slot.clone(), Arc::clone(&handle.audio));
        handle
            .directories
            .install(&directory, member.ours.remote_id());
        let operation = CancellationToken::new();
        let mut join = pin!(
            handle
                .room_joins
                .join(vec![member.id.to_string()], &operation)
        );
        for _ in 0..steps {
            yield_now().await;
            assert!(poll!(join.as_mut()).is_pending());
        }
        if controller_runs {
            yield_now().await;
        }
        let waits_for_the_room = steps > 3;
        while waits_for_the_room && handle.current_room_generation().await.is_none() {
            assert!(poll!(join.as_mut()).is_pending());
            yield_now().await;
        }

        operation.cancel();
        // In half of the rounds the controller hears of it before the join does.
        if controller_runs {
            yield_now().await;
        }
        let joined = timeout(Duration::from_secs(5), join).await;

        let joined = joined.expect("the join goes on").unwrap();
        let published = waits_for_the_room;
        assert_eq!(joined.is_some(), published, "after {steps} steps");
        assert_eq!(handle.call_slot.current(), CallSlotState::Idle);
        assert_eq!(handle.current_room_generation().await, None);
        // A microphone that was still opening closes once it has opened.
        wait_until("the microphone to close", || {
            studio.microphones_in_use.load(Relaxed) == 0
        })
        .await;
        if steps < 2 || (steps == 2 && !controller_runs) {
            assert_eq!(studio.microphones_opened.load(Relaxed), 0);
        }
        handle.events.flush_invocations().await;
        let heard = states.lock().unwrap();
        assert!(published || heard.is_empty(), "{heard:?}");
    }
}

#[tokio::test]
async fn a_hang_up_while_the_members_are_told_ends_the_join_with_its_room() {
    let member = Member::new().await;
    let studio = Studio::default();
    let handle = handle(&studio, &Arc::default(), |_| {});
    // It never answers, which holds the join.
    let (directory, _task) =
        DirectoryHandle::new(handle.call_slot.clone(), Arc::clone(&handle.audio));
    handle
        .directories
        .install(&directory, member.ours.remote_id());
    let operation = CancellationToken::new();
    let members = vec![member.id.to_string()];
    let mut join = pin!(handle.room_joins.join(members, &operation));
    while handle.current_room_generation().await.is_none() {
        assert!(poll!(join.as_mut()).is_pending());
        yield_now().await;
    }
    assert!(poll!(join.as_mut()).is_pending());

    let room = handle.call_slot.snapshot().id();
    assert!(handle.rooms.end_call(room).await);

    let joined = timeout(Duration::from_secs(5), join).await;
    let joined = joined.expect("the join goes on without its room");
    assert_eq!(joined.unwrap(), Some(room.0));
    assert_eq!(handle.call_slot.current(), CallSlotState::Idle);
    assert_eq!(studio.microphones_in_use.load(Relaxed), 0);
}

#[tokio::test]
async fn a_join_cancelled_while_the_user_selects_a_microphone_returns_at_once() {
    let studio = Studio::default();
    let handle = handle(&studio, &Arc::default(), |_| {});
    let operation = CancellationToken::new();
    let selecting = handle.audio.input_device.lock().await;
    let mut join = pin!(handle.room_joins.join(vec![], &operation));
    assert!(poll!(join.as_mut()).is_pending());

    operation.cancel();

    let joined = timeout(Duration::from_secs(5), join).await;
    assert_eq!(joined.expect("the join goes on").unwrap(), None);
    assert_eq!(handle.call_slot.current(), CallSlotState::Idle);
    drop(selecting);
}

#[tokio::test]
async fn a_join_cancelled_behind_a_shutdown_starts_no_controller() {
    let studio = Studio::default();
    let handle = handle(&studio, &Arc::default(), |_| {});
    let operation = CancellationToken::new();
    let shutdown = handle.room_joins.controllers.lock().await;
    let mut join = pin!(handle.room_joins.join(vec![], &operation));
    for _ in 0..2 {
        assert!(poll!(join.as_mut()).is_pending());
    }

    operation.cancel();

    assert_eq!(join.await.unwrap(), None);
    assert_eq!(handle.call_slot.current(), CallSlotState::Idle);
    assert!(shutdown.is_empty());
}

#[tokio::test]
async fn a_join_after_the_shutdown_began_opens_no_microphone() {
    let studio = Studio::default();
    let handle = handle(&studio, &Arc::default(), |_| {});
    handle.runtime.stop_manager.cancel();

    let joined = handle
        .room_joins
        .join(vec![], &CancellationToken::new())
        .await;

    assert_eq!(joined.unwrap(), None);
    assert_eq!(handle.call_slot.current(), CallSlotState::Idle);
    assert_eq!(studio.microphones_opened.load(Relaxed), 0);
}
