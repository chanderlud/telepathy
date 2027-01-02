//! One controller owns a room generation from input setup through teardown.
mod members;
mod startup;

use crate::engine::Result;
use crate::engine::call::slot::EndNotice;
use crate::engine::error::{AudioStreamError, CALL_END_GENERIC, Error};
use crate::engine::media::StatisticsCollectorState;
use crate::engine::media::connections::SharedConnections;
use crate::engine::media::devices::{AudioSession, InputHelper, OutputHelper};
use crate::engine::media::statistics::{MemberLeg, RoomStatistics, StatisticsReporter};
use crate::engine::room::{
    ROOM_TASK_JOIN_TIMEOUT, RoomController, RoomTaskOutcome, join_room_io_tasks_bounded,
    join_room_task_bounded, record_room_terminal_error, timeout,
};
use crate::engine::runtime::JoinHandle;
use crate::engine::session::messages::{RoomControl, RoomJoinAdmission, RoomMessage};
use crate::types::CallState;
use futures_util::FutureExt;
use iroh::endpoint::{Connection, VarInt};
use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::panic::AssertUnwindSafe;
use telepathy_audio::devices::AudioHost;
use tokio::sync::{
    mpsc::{Receiver, UnboundedReceiver, UnboundedSender},
    oneshot,
};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, instrument, warn};

struct RoomConnection<O: Send + 'static> {
    connection: Connection,
    /// Tells this leg from an earlier one on the same connection, which a member that
    /// left the room and rejoined on its session had.
    leg: u64,
    _output: OutputHelper<O>,
    _statistics: MemberLeg,
    handle: JoinHandle<Result<()>>,
    cancel: CancellationToken,
    terminal_sender: UnboundedSender<RoomControl>,
}

/// Resource-owning tasks registered before each cancellable wait.
struct RoomWorkers<O: Send + 'static> {
    input_handle: Option<JoinHandle<Result<()>>>,
    connections: HashMap<usize, RoomConnection<O>>,
    statistics_handle: Option<JoinHandle<()>>,
    terminal_error: Option<Error>,
    audio_session: Option<AudioSession>,
}

/// What a room runs with once its microphone is open and the room is published.
struct StartedRoom<I: Send + 'static> {
    connection_sender: SharedConnections,
    room_statistics: RoomStatistics,
    statistics_state: StatisticsCollectorState,
    stream_error_sender: UnboundedSender<AudioStreamError>,
    stream_error_receiver: UnboundedReceiver<AudioStreamError>,
    /// The outcome of the input task. A dropped sender means that the task panicked.
    input_done_rx: oneshot::Receiver<Result<()>>,
    /// Keeps the microphone open.
    input_helper: InputHelper<I>,
    statistics: StatisticsReporter,
}

#[derive(Clone, PartialEq, Eq)]
enum RoomControllerOutcome {
    Silent,
    /// Terminal room observation. `cleanup_room_controller` reports the `message` as it
    /// releases the call slot, after `room_state`.
    Notify {
        message: String,
    },
}

impl RoomControllerOutcome {
    fn generic_terminal() -> Self {
        Self::Notify {
            message: CALL_END_GENERIC.to_string(),
        }
    }

    fn into_notice(self) -> Option<EndNotice> {
        match self {
            RoomControllerOutcome::Silent => None,
            RoomControllerOutcome::Notify { message } => Some((message, false)),
        }
    }
}

impl<H> RoomController<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    #[instrument(name = "room.controller", skip_all,
        fields(room.hash = self.identity.hash, room.generation = self.identity.generation))]
    pub(super) async fn run(
        self,
        receiver: Receiver<RoomMessage>,
        ready_sender: oneshot::Sender<bool>,
        publication_receiver: oneshot::Receiver<()>,
        completion: oneshot::Sender<()>,
    ) {
        let mut workers = RoomWorkers {
            input_handle: None,
            connections: HashMap::new(),
            statistics_handle: None,
            terminal_error: None,
            audio_session: None,
        };
        let stop_io = CancellationToken::new();
        let driving = self.drive(
            receiver,
            ready_sender,
            publication_receiver,
            &stop_io,
            &mut workers,
        );
        // An audio driver can panic while it opens a device. The room still has to release
        // the call slot, and no other task does that for it.
        let outcome = AssertUnwindSafe(driving)
            .catch_unwind()
            .await
            .unwrap_or_else(|_| {
                error!(event = "room_controller_panicked");
                RoomControllerOutcome::generic_terminal()
            });
        self.cleanup_room_controller(&stop_io, workers, outcome)
            .await;
        let _ = completion.send(());
    }

    async fn drive(
        &self,
        receiver: Receiver<RoomMessage>,
        ready_sender: oneshot::Sender<bool>,
        publication_receiver: oneshot::Receiver<()>,
        stop_io: &CancellationToken,
        workers: &mut RoomWorkers<H::OutputStream>,
    ) -> RoomControllerOutcome {
        // Declared first, so the joins that still wait are refused after everything else
        // of the room is released.
        let mut receiver = PendingRoomJoinGuard::new(receiver);
        let starting = self.start(ready_sender, publication_receiver, stop_io, workers);
        let started = match starting.await {
            Ok(started) => started,
            Err(ended) => return ended,
        };
        self.serve(&mut receiver, started, stop_io, workers).await
    }

    /// Whether the room is ending. This consumes the permit of a pending hang-up, so a
    /// caller that sees `true` must end the room. Checked before each observation, so
    /// that the frontend never sees a room state after it hung up.
    fn teardown_pending(&self) -> bool {
        self.end_sessions.is_cancelled()
            || self.operation.is_cancelled()
            || self.end_call.notified().now_or_never().is_some()
    }

    /// Emits a non-terminal room state, which is abandoned once the controller's I/O
    /// stops so that it is never delivered late.
    fn observe(&self, state: CallState, stop_io: &CancellationToken) {
        self.events
            .room_state(self.room_owner, state, stop_io.clone());
    }

    async fn cleanup_room_controller(
        &self,
        stop_io: &CancellationToken,
        workers: RoomWorkers<H::OutputStream>,
        outcome: RoomControllerOutcome,
    ) {
        let RoomWorkers {
            input_handle,
            connections,
            statistics_handle,
            terminal_error,
            audio_session,
        } = workers;
        debug!(event = "room_processing_teardown_start");
        self.end_sessions.cancel();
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
        // If a stream still runs, iOS stops it and reports the deactivation as failed.
        drop(audio_session);
        self.devices.streams_closed().await;
        debug!(event = "room_processing_teardown_done");
        if let Some(mut statistics_handle) = statistics_handle {
            match timeout(ROOM_TASK_JOIN_TIMEOUT, &mut statistics_handle).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    warn!(event = "room_statistics_join_failed_on_teardown", ?error);
                    record_room_terminal_error(&mut terminal_error, error.into());
                }
                Err(error) => {
                    statistics_handle.abort();
                    warn!(event = "room_statistics_join_timed_out", ?error);
                    record_room_terminal_error(&mut terminal_error, error.into());
                }
            }
        }
        self.rooms
            .finish(
                self.identity.generation,
                self.room_owner,
                outcome.into_notice(),
            )
            .await;
        if let Some(error) = terminal_error {
            error!(event = "room_controller_terminated_with_error", ?error);
        }
    }
}

struct PendingRoomJoinGuard(Receiver<RoomMessage>);

impl PendingRoomJoinGuard {
    fn new(receiver: Receiver<RoomMessage>) -> Self {
        Self(receiver)
    }
}

impl Drop for PendingRoomJoinGuard {
    fn drop(&mut self) {
        abort_pending_room_joins(&mut self.0);
    }
}

impl Deref for PendingRoomJoinGuard {
    type Target = Receiver<RoomMessage>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for PendingRoomJoinGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// Takes the leg `connection_id` out of the room and waits for its output task. A
/// `close_reason` closes its connection, which ends the member's session. Without one the
/// member can rejoin on that session. Returns whether the room had the leg, or the error
/// of a task whose failure ends the room.
async fn retire_leg<O: Send + 'static>(
    connections: &mut HashMap<usize, RoomConnection<O>>,
    senders: &SharedConnections,
    connection_id: usize,
    event_kind: &'static str,
    close_reason: Option<&'static [u8]>,
) -> Result<bool> {
    let Some(mut leg) = connections.remove(&connection_id) else {
        return Ok(false);
    };
    senders.remove(&leg.connection);
    leg.cancel.cancel();
    if let Some(reason) = close_reason {
        leg.connection.close(VarInt::from_u32(0), reason);
    }
    match join_room_task_bounded(&mut leg.handle, "room_output", event_kind).await {
        RoomTaskOutcome::PeerLocal => Ok(true),
        RoomTaskOutcome::Terminal(error) => Err(error),
    }
}

fn abort_pending_room_joins(receiver: &mut Receiver<RoomMessage>) {
    while let Ok(message) = receiver.try_recv() {
        if let RoomMessage::Join {
            admission_sender, ..
        } = message
        {
            let _ = admission_sender.send(RoomJoinAdmission::Aborted);
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
