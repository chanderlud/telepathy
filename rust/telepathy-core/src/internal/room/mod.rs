mod controller;
mod join;
mod registry;

pub(crate) use join::{MAX_ROOM_MEMBERS, RoomJoins};
#[cfg(feature = "flutter")]
pub(crate) use registry::room_hash;
pub(crate) use registry::{RoomIdentity, RoomRegistry};

use crate::internal::Result;
use crate::internal::call::slot::CallId;
use crate::internal::directory::RoomSessions;
use crate::internal::error::Error;
use crate::internal::frontend_events::FrontendEvents;
use crate::internal::media::{CapturePlan, audio::AudioDevices};
use crate::internal::runtime::JoinHandle;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
#[cfg(not(target_family = "wasm"))]
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::warn;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::timeout;

const ROOM_TASK_JOIN_TIMEOUT: Duration = Duration::from_secs(5);

struct RoomController<H> {
    rooms: Arc<RoomRegistry>,
    sessions: RoomSessions,
    devices: AudioDevices<H>,
    capture: Arc<CapturePlan>,
    events: FrontendEvents,
    end_sessions: CancellationToken,
    end_call: Arc<Notify>,
    operation: CancellationToken,
    room_owner: CallId,
    identity: RoomIdentity,
}

/// How a room task ended. `PeerLocal` covers an expected connection failure and a task
/// that exceeded [`ROOM_TASK_JOIN_TIMEOUT`], whose destructors may not have run yet.
/// `Terminal` is a panic, which can mean corrupted shared state and ends the room.
enum RoomTaskOutcome {
    PeerLocal,
    Terminal(Error),
}

fn record_room_terminal_error(slot: &mut Option<Error>, error: Error) {
    if slot.is_none() {
        *slot = Some(error);
    }
}

async fn join_room_io_tasks_bounded(
    handles: impl IntoIterator<Item = JoinHandle<Result<()>>>,
    task_kind: &'static str,
    event_kind: &'static str,
) -> Option<Error> {
    let mut terminal_error = None;
    for mut handle in handles {
        if let RoomTaskOutcome::Terminal(error) =
            join_room_task_bounded(&mut handle, task_kind, event_kind).await
        {
            record_room_terminal_error(&mut terminal_error, error);
        }
    }
    terminal_error
}

async fn join_room_task_bounded(
    handle: &mut JoinHandle<Result<()>>,
    task_kind: &'static str,
    event_kind: &'static str,
) -> RoomTaskOutcome {
    match timeout(ROOM_TASK_JOIN_TIMEOUT, &mut *handle).await {
        Ok(Ok(Ok(()))) => RoomTaskOutcome::PeerLocal,
        Ok(Ok(Err(error))) => {
            warn!(event = %format!("{task_kind}_closed_on_{event_kind}"), ?error);
            RoomTaskOutcome::PeerLocal
        }
        Ok(Err(error)) => {
            handle.abort();
            warn!(event = %format!("{task_kind}_join_failed_on_{event_kind}"), ?error);
            RoomTaskOutcome::Terminal(error.into())
        }
        Err(error) => {
            handle.abort();
            warn!(event = %format!("{task_kind}_timed_out_on_{event_kind}"), ?error);
            RoomTaskOutcome::PeerLocal
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::TelepathyHandle;
    use crate::internal::directory::DirectoryHandle;
    use crate::internal::error::ErrorKind;
    use crate::internal::media::EarlyCallState;
    use crate::internal::messages::{RoomJoinAdmission, RoomMessage};
    use crate::internal::runtime::spawn_task;
    use crate::internal::session::SessionState;
    use crate::internal::video::VideoSessions;
    use crate::internal::video::call::tests::iroh_pair;
    use crate::overlay::Overlay;
    use crate::types::{CallState, CodecConfig, CoreEvent, NetworkConfig, ScreenshareConfig};
    use iroh::endpoint::{Connection, ConnectionError};
    use std::sync::Mutex;
    use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
    use tokio::sync::{mpsc::unbounded_channel, oneshot};

    /// A failed connection is a member's own matter. A panic ends the room, and the first
    /// one is reported.
    #[tokio::test]
    async fn only_a_task_that_panicked_ends_the_room() {
        let ended = || spawn_task(async { Ok(()) });
        let failed = || spawn_task(async { Err(ErrorKind::TransportRecv.into()) });
        let panicked = |reason: &'static str| spawn_task(async move { panic!("{reason}") });

        let harmless = join_room_io_tasks_bounded([ended(), failed()], "test", "teardown").await;
        assert!(harmless.is_none());

        let tasks = [ended(), panicked("first"), failed(), panicked("second")];
        let error = join_room_io_tasks_bounded(tasks, "test", "teardown").await;
        let error = error.unwrap().to_string();
        assert!(error.contains("first"), "{error}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_task_that_does_not_stop_is_given_up_and_aborted() {
        let (held, released) = tokio::sync::oneshot::channel::<()>();
        let stuck = spawn_task(async move {
            let _held = held;
            std::future::pending().await
        });

        let outcome = join_room_io_tasks_bounded([stuck], "test", "teardown").await;

        assert!(outcome.is_none());
        assert!(released.await.is_err(), "the task is gone");
    }
    /// The handshake gave up before the controller could tell it of the admission.
    #[tokio::test]
    async fn an_admission_that_nobody_takes_leaves_the_room_as_it_was() {
        let states = Arc::new(Mutex::new(Vec::new()));
        let handle = {
            let states = Arc::clone(&states);
            TelepathyHandle::new(
                MockAudioHost::new(MockAudioInput::default(), 48_000, MockAudioOutput, 48_000),
                &NetworkConfig::default(),
                &ScreenshareConfig::default(),
                &Overlay::default(),
                &CodecConfig::new(false, false, 5.0),
                Arc::new(move |event| {
                    if let CoreEvent::Call { state, .. } = event {
                        states.lock().unwrap().push(state);
                    }
                    Box::pin(async { Ok(()) })
                }),
            )
        };
        let [first, second, third] = [iroh_pair().await, iroh_pair().await, iroh_pair().await];
        let member = first.0.id();
        let (directory, task) =
            DirectoryHandle::new(handle.call_slot.clone(), Arc::clone(&handle.audio));
        tokio::spawn(task.run());
        handle.directories.install(&directory, first.1.id());
        let session = Arc::new(SessionState::new(VideoSessions::new(
            String::new(),
            unbounded_channel().0,
        )));
        let scopes = [(); 3].map(|()| CancellationToken::new());
        directory
            .admit(member, Arc::clone(&session), true, scopes)
            .await;
        let members = vec![member.to_string(), first.1.id().to_string()];
        let operation = CancellationToken::new();
        handle.room_joins.join(members, &operation).await.unwrap();
        let room = handle.rooms.active_for(&member).await.unwrap();
        let (controller, _) = handle
            .rooms
            .await_handshake(&operation, &member, room)
            .await
            .unwrap()
            .unwrap();
        let capture = handle
            .devices
            .plan_room_capture(handle.call_slot.snapshot().id())
            .await
            .unwrap();
        let join = async |connection: &Connection, admission_sender| {
            let message = RoomMessage::Join {
                connection: connection.clone(),
                state: EarlyCallState {
                    peer: member,
                    capture: capture.clone(),
                    remote_configuration: capture.header().clone(),
                },
                session_id: session.id(),
                terminal_sender: unbounded_channel().0,
                admission_sender,
            };
            controller.send(message).await.unwrap();
        };
        let leave = async |connection: &Connection| {
            let message = RoomMessage::Leave {
                peer: member,
                connection_id: connection.stable_id(),
            };
            controller.send(message).await.unwrap();
        };
        let refused = async |peer: &Connection| {
            let closed = timeout(Duration::from_secs(5), peer.closed()).await;
            let Ok(ConnectionError::ApplicationClosed(close)) = closed else {
                panic!("the room closes the connection: {closed:?}");
            };
            assert_eq!(close.reason.as_ref(), b"admission canceled");
        };

        let member_states = || {
            let states = states.lock().unwrap();
            let states = states
                .iter()
                .filter(|state| matches!(state, CallState::RoomJoin(_) | CallState::RoomLeave(_)));
            states.map(|state| format!("{state:?}")).collect::<Vec<_>>()
        };
        // No connection of the member is in the room yet.
        join(&first.3, oneshot::channel().0).await;
        refused(&first.2).await;
        leave(&first.3).await;
        // One is, and stays when a newer one is not admitted.
        let (admission_sender, admission) = oneshot::channel();
        join(&second.3, admission_sender).await;
        assert_eq!(admission.await, Ok(RoomJoinAdmission::Admitted));
        join(&third.3, oneshot::channel().0).await;
        refused(&third.2).await;
        leave(&third.3).await;
        // The answer to a second join on a connection shows that the room got this far.
        let (admission_sender, admission) = oneshot::channel();
        join(&second.3, admission_sender).await;
        assert_eq!(admission.await, Ok(RoomJoinAdmission::Aborted));
        handle.events.flush_invocations().await;
        assert_eq!(member_states(), [format!("RoomJoin(\"{member}\")")]);
        assert!(second.2.close_reason().is_none());
        leave(&second.3).await;

        let left = async {
            while member_states().len() < 2 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        _ = timeout(Duration::from_secs(5), left).await;
        assert_eq!(
            member_states(),
            [
                format!("RoomJoin(\"{member}\")"),
                format!("RoomLeave(\"{member}\")")
            ]
        );
        handle.end_call().await;
    }
}
