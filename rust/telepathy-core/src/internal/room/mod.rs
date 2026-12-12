mod join;
mod registry;
pub(crate) use registry::RoomRegistry;

use crate::internal::Result;
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::error::Error;
#[cfg(target_os = "ios")]
use crate::internal::media::audio::deactivate_audio_session;
use crate::internal::runtime::{
    JoinHandle, RoomControllerCleanup, RoomControllerOutcome, TelepathyCore,
};
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
#[cfg(not(target_family = "wasm"))]
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, warn};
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

    pub(crate) async fn cleanup_room_controller(
        &self,
        stop_io: &CancellationToken,
        cleanup: RoomControllerCleanup<H::OutputStream>,
    ) -> RoomControllerOutcome {
        let RoomControllerCleanup {
            end_sessions,
            room_owner,
            room_generation,
            input_handle,
            connections,
            statistics_handle,
            terminal_error,
            outcome,
        } = cleanup;

        debug!(event = "room_processing_teardown_start");
        end_sessions.cancel();
        #[cfg(target_os = "ios")]
        deactivate_audio_session();
        #[cfg(target_family = "wasm")]
        {
            *self.web_input.lock().await = None;
        }
        stop_io.cancel();
        let mut terminal_error = terminal_error;
        if let Some(error) =
            join_room_io_tasks_bounded(input_handle, "room_input", "teardown").await
        {
            record_room_terminal_error(&mut terminal_error, error);
        }
        if let Some(error) = join_room_io_tasks_bounded(
            connections
                .into_values()
                .map(|connection| connection.handle),
            "room_output",
            "teardown",
        )
        .await
        {
            record_room_terminal_error(&mut terminal_error, error);
        }
        debug!(event = "room_processing_teardown_done");
        self.rooms.clear_generation(room_generation).await;
        // Release the slot only against the exact `room_owner` snapshot.
        if let Err(error) = self.core_state.call_slot.release_if_match(room_owner) {
            warn!(event = "room_call_slot_release_failed_on_teardown", ?error);
            record_room_terminal_error(&mut terminal_error, error);
        }
        if let Some(mut statistics_handle) = statistics_handle {
            match timeout(ROOM_TASK_JOIN_TIMEOUT, &mut statistics_handle).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    warn!(event = "room_statistics_join_failed_on_teardown", ?error);
                    record_room_terminal_error(&mut terminal_error, error.into());
                }
                Err(error) => {
                    abort_room_task(&statistics_handle);
                    warn!(event = "room_statistics_join_timed_out", ?error);
                    record_room_terminal_error(&mut terminal_error, error.into());
                }
            }
        }
        if let Some(error) = terminal_error {
            error!(event = "room_controller_terminated_with_error", ?error);
        }
        outcome
    }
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
pub(crate) enum RoomTaskOutcome {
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
pub(crate) async fn join_room_task_bounded(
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
