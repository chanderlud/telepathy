mod controller;
mod join;
mod registry;

pub(crate) use join::{MAX_ROOM_MEMBERS, RoomJoins};
#[cfg(feature = "flutter")]
pub(crate) use registry::room_hash;
pub(crate) use registry::{RoomIdentity, RoomRegistry};

use crate::engine::Result;
use crate::engine::call::slot::CallId;
use crate::engine::directory::RoomSessions;
use crate::engine::error::Error;
use crate::engine::frontend_events::FrontendEvents;
use crate::engine::media::{CapturePlan, devices::AudioDevices};
use crate::engine::runtime::JoinHandle;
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

struct RoomController<H: telepathy_audio::devices::AudioHost> {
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
    use crate::engine::error::ErrorKind;
    use crate::engine::runtime::spawn_task;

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
}
