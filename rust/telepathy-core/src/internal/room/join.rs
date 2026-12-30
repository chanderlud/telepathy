//! Caller-owned room setup and the handoff to a tracked controller.
use super::{RoomController, RoomRegistry};
use crate::internal::Result;
use crate::internal::directory::RoomSessions;
use crate::internal::error::ErrorKind;
use crate::internal::frontend_events::FrontendEvents;
use crate::internal::media::audio::AudioDevices;
use crate::internal::runtime::{JoinHandle, RuntimeIntent, spawn_task};
use futures_util::FutureExt;
use iroh::PublicKey;
use std::sync::Arc;
use telepathy_audio::devices::AudioHost;
use tokio::sync::{Mutex, Notify, mpsc::channel, oneshot};
use tokio_util::sync::CancellationToken;
use tracing::{Instrument, error, info};

/// The largest room, counting the local user. A room keeps state for each member
/// and dials it.
pub(crate) const MAX_ROOM_MEMBERS: usize = 256;

/// Runs each room join on its caller's task until the controller takes over,
/// and keeps every controller it spawned so shutdown can join them.
pub(crate) struct RoomJoins<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    rooms: Arc<RoomRegistry>,
    sessions: RoomSessions,
    devices: AudioDevices<H>,
    events: FrontendEvents,
    runtime: Arc<RuntimeIntent>,
    controllers: Mutex<Vec<JoinHandle<()>>>,
}

impl<H> RoomJoins<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(crate) fn new(
        rooms: Arc<RoomRegistry>,
        sessions: RoomSessions,
        devices: AudioDevices<H>,
        events: FrontendEvents,
        runtime: Arc<RuntimeIntent>,
    ) -> Self {
        Self {
            rooms,
            sessions,
            devices,
            events,
            runtime,
            controllers: Mutex::default(),
        }
    }

    /// Joins every room controller spawned so far. Shutdown calls this after sealing
    /// registration, so none can be added behind it. A controller stays registered until
    /// it has finished, so a shutdown that is dropped here leaves the rest for the next
    /// one to join.
    pub(crate) async fn join_controllers(&self) {
        let mut controllers = self.controllers.lock().await;
        log_joining_room_controllers(controllers.len());
        while let Some(handle) = controllers.first_mut() {
            let joined = handle.await;
            controllers.remove(0);
            if let Err(error) = joined {
                error!(event = "shutdown_task_join_failed", error = %error);
            }
        }
    }

    pub(crate) async fn join(
        &self,
        member_strings: Vec<String>,
        operation: &CancellationToken,
    ) -> Result<Option<u32>> {
        if member_strings.len() > MAX_ROOM_MEMBERS {
            return Err(ErrorKind::RoomTooLarge.into());
        }

        let members = member_strings
            .iter()
            .map(|member| member.parse())
            .collect::<std::result::Result<Vec<PublicKey>, _>>()
            .map_err(|_| ErrorKind::InvalidContactFormat)?;

        let mut join = self.rooms.begin_join(&members, operation)?;
        // Checked after the join is registered, so that a block which comes later finds
        // the join and ends it.
        if let Some(blocked) = members.iter().find(|peer| self.runtime.is_blocked(**peer)) {
            return Err(ErrorKind::PeerBlocked(*blocked).into());
        }
        let room_owner = join.owner();
        // A room that fails after this reports its end under this id.
        let joined = Some(room_owner.0);
        let join_cancel = join.cancellation();
        // `shutdown` cancels `stop_manager` before it cancels the pending join, so a join
        // installed after that sweep sees the stopped manager here.
        if self.runtime.stop_manager.is_cancelled() {
            join_cancel.cancel();
        }
        let operation = &join_cancel;

        if operation.is_cancelled() {
            return Ok(None);
        }

        let (sender, receiver) = channel(32);
        let cancel = CancellationToken::new();
        let end_call = Arc::new(Notify::new());
        let capture = tokio::select! {
            capture = self.devices.plan_room_capture(room_owner) => capture?,
            _ = operation.cancelled() => return Ok(None),
        };
        // Yield once, so that a caller that gave up while the device answered drops the
        // join here, before a controller opens the input device.
        tokio::task::yield_now().await;
        if operation.is_cancelled() {
            return Ok(None);
        }
        join.announce_capture(&capture);
        let identity = join.identity();
        let (ready_sender, ready_receiver) = oneshot::channel();
        let (publication_sender, publication_receiver) = oneshot::channel();
        let (controller_completion_sender, mut controller_completion_receiver) = oneshot::channel();
        let sessions = self.sessions.clone();
        let controller = RoomController {
            rooms: self.rooms.clone(),
            sessions: sessions.clone(),
            devices: self.devices.clone(),
            capture: capture.clone(),
            events: self.events.clone(),
            end_sessions: cancel.clone(),
            end_call: end_call.clone(),
            operation: operation.clone(),
            room_owner,
            identity,
        }
        .run(
            receiver,
            ready_sender,
            publication_receiver,
            controller_completion_sender,
        )
        .in_current_span();
        if !register_controller(&self.controllers, operation, controller).await {
            return Ok(None);
        }
        join.controller_spawned();

        let setup_has_stream_error = tokio::select! {
            // The controller hears the cancellation too and gives up its setup. The join
            // was cancelled all the same.
            biased;
            _ = operation.cancelled() => {
                drop(join);
                abort_room_generation(&cancel, &end_call, &mut controller_completion_receiver)
                    .await;
                return Ok(None);
            }
            ready = ready_receiver => match ready {
                Ok(value) => value,
                Err(_) => {
                    // Setup failed before publication. The controller still owns teardown.
                    let _ = controller_completion_receiver.await;
                    return Ok(joined);
                }
            },
        };

        // Publish this generation before the controller can process stream errors.
        let Some(publication) = join
            .publish(sender, cancel.clone(), end_call.clone(), capture)
            .await
        else {
            abort_room_generation(&cancel, &end_call, &mut controller_completion_receiver).await;
            return Ok(None);
        };
        if operation.is_cancelled() {
            drop(publication_sender);
            abort_room_generation(&cancel, &end_call, &mut controller_completion_receiver).await;
            return Ok(None);
        }
        if publication_sender.send(()).is_err() || setup_has_stream_error {
            return Ok(joined);
        }

        if operation.is_cancelled() {
            abort_room_generation(&cancel, &end_call, &mut controller_completion_receiver).await;
            return Ok(None);
        }
        publication.stop_previous();
        if !members.is_empty() {
            tokio::select! {
                biased;
                _ = operation.cancelled() => {
                    abort_room_generation(&cancel, &end_call, &mut controller_completion_receiver).await;
                }
                _ = cancel.cancelled() => { let _ = controller_completion_receiver.await; }
                _ = sessions.notify_members(&members, identity.generation) => {}
            }
        }
        Ok(joined)
    }
}

/// Shutdown cancels unpublished joins before draining this same list. If it
/// wins the lock, even a simultaneously ready lock must not allow a late spawn.
async fn register_controller(
    handles: &Mutex<Vec<JoinHandle<()>>>,
    operation: &CancellationToken,
    controller: impl Future<Output = ()> + Send + 'static,
) -> bool {
    let mut handles = tokio::select! {
        guard = handles.lock() => guard,
        _ = operation.cancelled() => return false,
    };
    if operation.is_cancelled() {
        return false;
    }
    // Drops the handles of rooms that are over, which would otherwise stay until
    // shutdown.
    handles.retain_mut(|handle| match handle.now_or_never() {
        None => true,
        Some(finished) => {
            if let Err(error) = finished {
                error!(event = "room_controller_join_failed", error = %error);
            }
            false
        }
    });
    handles.push(spawn_task(controller));
    true
}

/// Ends the room generation whose `end_sessions` token is `cancel`, and waits until its
/// controller has released the slot.
async fn abort_room_generation(
    cancel: &CancellationToken,
    end_call: &Notify,
    completion: &mut oneshot::Receiver<()>,
) {
    cancel.cancel();
    end_call.notify_one();
    let _ = completion.await;
}

/// A plain function, because a `tracing` call inside `join_controllers` would become part
/// of the `shutdown()` future and take it past rustc's query depth limit.
fn log_joining_room_controllers(count: usize) {
    info!(event = "shutdown_joining_room_controllers", count);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::call::slot::{CallSlot, CallSlotState};
    use crate::internal::directory::DirectoryHandle;
    use crate::internal::room::RoomRegistry;
    use crate::internal::room::controller::tests::{Member, Studio, handle, wait_until};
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
}
