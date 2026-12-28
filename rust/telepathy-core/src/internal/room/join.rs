//! Caller-owned room setup and the handoff to a tracked controller.
use super::{RoomController, RoomRegistry};
use crate::internal::Result;
use crate::internal::directory::RoomSessions;
use crate::internal::error::ErrorKind;
use crate::internal::frontend_events::FrontendEvents;
use crate::internal::media::audio::AudioDevices;
use crate::internal::runtime::{JoinHandle, RuntimeIntent, spawn_task};
use futures_util::FutureExt;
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

        let members: Vec<_> = member_strings
            .into_iter()
            .filter_map(|member| member.parse().ok())
            .collect();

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
        // The device query can block this worker. Yield once, so that a caller that gave
        // up meanwhile drops the join here, before a controller opens the input device.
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
            ready = ready_receiver => match ready {
                Ok(value) => value,
                Err(_) => {
                    // Setup failed before publication. The controller still owns teardown.
                    let _ = controller_completion_receiver.await;
                    return Ok(joined);
                }
            },
            _ = operation.cancelled() => {
                drop(join);
                abort_room_generation(&cancel, &end_call, &mut controller_completion_receiver)
                    .await;
                return Ok(None);
            }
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
    use crate::internal::call::slot::CallSlot;
    use crate::internal::room::RoomRegistry;
    use std::pin::pin;
    use std::task::{Context, Waker};

    #[tokio::test]
    async fn a_new_room_drops_the_handles_of_finished_ones() {
        let handles = Mutex::default();
        let operation = CancellationToken::new();
        for _ in 0..25 {
            assert!(register_controller(&handles, &operation, async {}).await);
            tokio::task::yield_now().await;
        }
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
        let handles = Mutex::default();
        let drain = handles.lock().await;
        let slot = CallSlot::default();
        let rooms = RoomRegistry::new(&slot);
        let operation = CancellationToken::new();
        let join = rooms.begin_join(&[], &operation).unwrap();
        let cancel = join.cancellation();
        let mut registration = pin!(register_controller(&handles, &cancel, async {}));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(registration.as_mut().poll(&mut cx).is_pending());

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
