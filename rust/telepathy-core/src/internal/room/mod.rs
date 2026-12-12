mod controller;
mod join;
mod registry;
pub(crate) use registry::{RoomIdentity, RoomRegistry};

use crate::internal::Result;
use crate::internal::call::slot::CallSlotSnapshot;
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::directory::RoomSessions;
use crate::internal::error::Error;
use crate::internal::media::audio::AudioDevices;
use crate::internal::runtime::{JoinHandle, TelepathyCore};
use std::sync::Arc;
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use tokio::sync::Notify;
#[cfg(not(target_family = "wasm"))]
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::warn;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::timeout;

const ROOM_TASK_JOIN_TIMEOUT: Duration = Duration::from_secs(5);

impl<C, H> TelepathyCore<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub async fn current_room_generation(&self) -> Option<u64> {
        self.rooms.current_generation().await
    }
}

struct RoomController<C, H> {
    rooms: Arc<RoomRegistry>,
    sessions: RoomSessions,
    devices: AudioDevices<H>,
    callbacks: Arc<C>,
    end_sessions: CancellationToken,
    end_call: Arc<Notify>,
    operation: CancellationToken,
    room_owner: CallSlotSnapshot,
    identity: RoomIdentity,
}

/// Bounded join classification for room tasks.
///
/// `PeerLocal` covers expected connection closure: the task completed cleanly,
/// returned an `Err` from a peer-side condition (e.g. socket close), or was
/// aborted after exceeding [`ROOM_TASK_JOIN_TIMEOUT`]. The owning connection
/// is already removed by the caller and the task itself is aborted before
/// this verdict is returned, so a slow peer-output shutdown stays scoped to
/// that peer and never tears down the rest of the room.
///
/// `Terminal` covers genuinely unexpected failures: a panic or `JoinError`
/// observed while awaiting the handle. These can indicate corrupted shared
/// state and propagate as terminal room errors with user-visible notification.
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

fn abort_room_task<T>(handle: &JoinHandle<T>) {
    #[cfg(all(feature = "native", not(feature = "flutter")))]
    handle.abort();

    #[cfg(not(all(feature = "native", not(feature = "flutter"))))]
    let _ = handle;
}

/// Joins a room task with a bounded timeout and classifies the outcome.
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
            abort_room_task(handle);
            warn!(event = %format!("{task_kind}_join_failed_on_{event_kind}"), ?error);
            RoomTaskOutcome::Terminal(error.into())
        }
        Err(error) => {
            abort_room_task(handle);
            warn!(event = %format!("{task_kind}_timed_out_on_{event_kind}"), ?error);
            RoomTaskOutcome::PeerLocal
        }
    }
}
