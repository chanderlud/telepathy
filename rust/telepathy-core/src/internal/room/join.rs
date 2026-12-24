//! Caller-owned room setup and the handoff to a tracked controller.
use super::{RoomController, RoomRegistry};
use crate::internal::Result;
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::directory::RoomSessions;
use crate::internal::error::ErrorKind;
use crate::internal::frontend_events::FrontendEvents;
use crate::internal::media::audio::AudioDevices;
use crate::internal::runtime::{JoinHandle, spawn_task};
use iroh::SecretKey;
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
pub(crate) struct RoomJoins<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    rooms: Arc<RoomRegistry>,
    sessions: RoomSessions,
    devices: AudioDevices<H>,
    callbacks: Arc<C>,
    events: FrontendEvents,
    /// The handle's shutdown signal. A join that starts after shutdown has
    /// cancelled unpublished joins cancels itself.
    stopped: CancellationToken,
    controllers: Mutex<Vec<JoinHandle<()>>>,
}

impl<C, H> RoomJoins<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(crate) fn new(
        rooms: Arc<RoomRegistry>,
        sessions: RoomSessions,
        devices: AudioDevices<H>,
        callbacks: Arc<C>,
        events: FrontendEvents,
        stopped: CancellationToken,
    ) -> Self {
        Self {
            rooms,
            sessions,
            devices,
            callbacks,
            events,
            stopped,
            controllers: Mutex::default(),
        }
    }

    /// Joins every room controller spawned so far. Shutdown calls this after
    /// sealing registration, so no controller can be added behind it. A
    /// controller never waits for the frontend, so this waits only for teardown.
    ///
    /// Cancel-safe: each controller stays registered until it has finished,
    /// so a shutdown that is dropped while it waits here leaves the rest for
    /// the next `shutdown()` to join instead of detaching them.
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
    ) -> Result<()> {
        if member_strings.len() > MAX_ROOM_MEMBERS {
            return Err(ErrorKind::RoomTooLarge.into());
        }

        // Parse the exact authorized member set before claiming RoomCall ownership.
        let members: Vec<_> = member_strings
            .into_iter()
            .filter_map(|member| member.parse().ok())
            .collect();

        let mut join = self.rooms.begin_join(&members, operation)?;
        let room_owner = join.owner();
        let join_cancel = join.cancellation();
        // `shutdown` cancels `stop_manager` before it cancels the pending join, so a join
        // installed after that sweep sees the stopped manager here.
        if self.stopped.is_cancelled() {
            join_cancel.cancel();
        }
        let operation = &join_cancel;

        if operation.is_cancelled() {
            return Ok(());
        }

        #[cfg(target_family = "wasm")]
        {
            self.devices.init_web_audio().await?;
            if operation.is_cancelled() {
                return Ok(());
            }
        }

        // delivers messages from each session to the room controller
        let (sender, receiver) = channel(32);
        // cancels all processing threads
        let cancel = CancellationToken::new();
        // gracefully ends the room call
        let end_call = Arc::new(Notify::new());
        // the same early call state is used throughout the room, the real peer ids are set later
        let call_state = tokio::select! {
            state = self.devices.setup_call(SecretKey::generate().public()) => state?,
            _ = operation.cancelled() => return Ok(()),
        };
        // `setup_call` can block this worker on a device query. Yield once so a caller that
        // aborted or timed out the join meanwhile drops it here, before a controller opens
        // the input device, then re-check cancellation for an `end_call` or `shutdown`
        // that arrived during the query.
        tokio::task::yield_now().await;
        if operation.is_cancelled() {
            return Ok(());
        }
        let identity = join.identity();
        let (ready_sender, ready_receiver) = oneshot::channel();
        let (publication_sender, publication_receiver) = oneshot::channel();
        let (controller_completion_sender, mut controller_completion_receiver) = oneshot::channel();
        let sessions = self.sessions.clone();
        let controller = RoomController {
            rooms: self.rooms.clone(),
            sessions: sessions.clone(),
            devices: self.devices.clone(),
            callbacks: self.callbacks.clone(),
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
            return Ok(());
        }
        join.controller_spawned();

        let setup_has_stream_error = tokio::select! {
            ready = ready_receiver => match ready {
                Ok(value) => value,
                Err(_) => {
                    // Setup failed before publication. The controller still owns teardown.
                    let _ = controller_completion_receiver.await;
                    return Ok(());
                }
            },
            _ = operation.cancelled() => {
                drop(join);
                abort_room_generation(&cancel, &end_call, &mut controller_completion_receiver)
                    .await;
                return Ok(());
            }
        };

        // Publish this generation before the controller can process stream errors.
        let Some(publication) = join
            .publish(sender, cancel.clone(), end_call.clone(), call_state)
            .await
        else {
            abort_room_generation(&cancel, &end_call, &mut controller_completion_receiver).await;
            return Ok(());
        };
        if operation.is_cancelled() {
            drop(publication_sender);
            abort_room_generation(&cancel, &end_call, &mut controller_completion_receiver).await;
            return Ok(());
        }
        if publication_sender.send(()).is_err() || setup_has_stream_error {
            return Ok(());
        }

        // clean up old state
        if operation.is_cancelled() {
            abort_room_generation(&cancel, &end_call, &mut controller_completion_receiver).await;
            return Ok(());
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
        Ok(())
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
    handles.push(spawn_task(controller));
    true
}

/// Tears down one room generation's controller and awaits its completion.
///
/// `cancel` is that generation's `end_sessions` token, so every post-spawn
/// cancellation branch in `join_room_with_operation` can route through this single
/// helper to signal the exact generation and wait for its slot/room_state release.
async fn abort_room_generation(
    cancel: &CancellationToken,
    end_call: &Notify,
    completion: &mut oneshot::Receiver<()>,
) {
    cancel.cancel();
    end_call.notify_one();
    let _ = completion.await;
}

/// Logged from a plain function: a `tracing` call inside `join_controllers`
/// becomes part of the `shutdown()` future, which is deep enough already that
/// crates instantiating it overflow rustc's query depth limit.
fn log_joining_room_controllers(count: usize) {
    info!(event = "shutdown_joining_room_controllers", count);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::call::slot::{CallSlot, CallSlotState};
    use crate::internal::room::RoomRegistry;
    use std::pin::pin;
    use std::task::{Context, Waker};

    #[tokio::test]
    async fn shutdown_while_waiting_for_registration_leaves_release_to_caller() {
        let handles = Mutex::default();
        let drain = handles.lock().await;
        let rooms = RoomRegistry::new(&CallSlot::default());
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
        assert_eq!(retry.owner().state, CallSlotState::RoomCall);
    }
}
