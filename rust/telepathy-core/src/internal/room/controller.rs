//! One controller owns a room generation from input setup through teardown.
use super::{
    ROOM_TASK_JOIN_TIMEOUT, RoomController, RoomTaskOutcome, join_room_io_tasks_bounded,
    join_room_task_bounded, record_room_terminal_error, timeout,
};
use crate::internal::Result;
use crate::internal::call::slot::EndNotice;
use crate::internal::error::{AudioStreamError, CALL_END_GENERIC, CallEndMessage, Error};
use crate::internal::media::EarlyCallState;
use crate::internal::media::connections::{
    DynamicConnection, SharedConnections, audio_input, audio_output,
};
use crate::internal::media::{
    StatisticsCollectorState,
    audio::{AudioSession, OutputHelper},
    statistics::statistics_collector,
};
use crate::internal::messages::{GoodbyeReason, RoomControl, RoomJoinAdmission, RoomMessage};
use crate::internal::runtime::{JoinHandle, spawn_task};
use crate::types::CallState;
use futures_util::stream::FuturesUnordered;
use futures_util::{FutureExt, StreamExt};
use iroh::PublicKey;
use iroh::endpoint::{Connection, VarInt};
use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::panic::AssertUnwindSafe;
use std::sync::atomic::Ordering::Relaxed;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::{
    mpsc::{Receiver, UnboundedSender, unbounded_channel},
    oneshot,
};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, instrument, warn};
use uuid::Uuid;

struct RoomConnection<O: Send + 'static> {
    connection: Connection,
    /// Tells this leg from an earlier one on the same connection, which a member that
    /// left the room and rejoined on its session had.
    leg: u64,
    _output: OutputHelper<O>,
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
        let mut receiver = PendingRoomJoinGuard::new(receiver);
        let end_sessions = &self.end_sessions;
        let operation = &self.operation;
        let end_call = &self.end_call;
        if end_sessions.is_cancelled() || operation.is_cancelled() {
            return RoomControllerOutcome::Silent;
        }
        let activated = select! {
            _ = end_sessions.cancelled() => return RoomControllerOutcome::Silent,
            _ = operation.cancelled() => return RoomControllerOutcome::Silent,
            activated = self.devices.activate_session() => activated,
        };
        match activated {
            Ok(audio_session) => workers.audio_session = Some(audio_session),
            Err(error) => {
                drop(ready_sender);
                let message = CallEndMessage::from_error(&error).into_string();
                workers.terminal_error = Some(error);
                return RoomControllerOutcome::Notify { message };
            }
        }

        let connection_sender = SharedConnections::default();
        let statistics_state = StatisticsCollectorState::new(None);
        // tracks connection state for peers keyed by transport stable id
        let connections = &mut workers.connections;
        // Numbers the legs, so an output task's completion retires only its own leg.
        let mut next_leg: u64 = 0;
        let mut peer_connections: HashMap<PublicKey, usize> = HashMap::new();
        let (stream_error_sender, mut stream_error_receiver) = unbounded_channel();
        let terminal_error = &mut workers.terminal_error;
        // Each per-peer output task reports its connection and leg here when it returns,
        // so that its entry is removed promptly.
        let (output_completion_tx, mut output_completion_rx) =
            unbounded_channel::<(usize, u64, Result<()>)>();
        // The input task reports its outcome here. A dropped sender means that the task
        // panicked.
        let (input_done_tx, mut input_done_rx) = oneshot::channel::<Result<()>>();

        let mut input_helper = match select! {
            _ = end_sessions.cancelled() => return RoomControllerOutcome::Silent,
            _ = operation.cancelled() => return RoomControllerOutcome::Silent,
            result = self.devices.setup_input(
                self.room_owner,
                &self.capture,
                self.capture.codec_options(),
                &statistics_state,
                end_call,
                stream_error_sender.clone(),
            ) => result,
        } {
            Ok(helper) => helper,
            Err(error) => {
                drop(ready_sender);
                let message = CallEndMessage::from_error(&error).into_string();
                *terminal_error = Some(error);
                return RoomControllerOutcome::Notify { message };
            }
        };

        // An input callback can fail synchronously from `open_input`. Preserve
        // that error until RoomState publication has completed.
        let pending_stream_error = stream_error_receiver.try_recv().ok();
        if ready_sender.send(pending_stream_error.is_some()).is_err() {
            return RoomControllerOutcome::Silent;
        }
        let publication_received = select! {
            _ = end_sessions.cancelled() => false,
            _ = operation.cancelled() => false,
            result = publication_receiver => result.is_ok(),
        };
        if !publication_received {
            return RoomControllerOutcome::Silent;
        }

        if let Some(error) = pending_stream_error {
            let message = CallEndMessage::from_stream_error(&error).into_string();
            *terminal_error = Some(error.into_error_kind().into());
            return RoomControllerOutcome::Notify { message };
        }

        // The completion channel wakes the loop. Cleanup joins the task itself.
        let input_connection_sender = connection_sender.clone();
        let input_audio_sequence = self.devices.controls.audio_sequence.clone();
        let input_stop_io = stop_io.clone();
        let input_receiver = input_helper.receiver();
        workers.input_handle = Some(spawn_task(async move {
            let result = audio_input(
                input_receiver,
                DynamicConnection::new(input_connection_sender, input_audio_sequence),
                input_stop_io,
            )
            .await;
            let _ = input_done_tx.send(result);
            Ok(())
        }));

        let statistics = self.devices.controls.statistics_posts.begin();
        workers.statistics_handle = Some(spawn_task(statistics_collector(
            statistics_state.clone(),
            self.events.clone(),
            stop_io.clone(),
            self.devices.controls.efficiency_mode.load(Relaxed),
            self.devices.controls.statistics_paused.clone(),
            statistics.clone(),
        )));

        if self.teardown_pending() {
            return RoomControllerOutcome::Silent;
        }
        self.observe(CallState::Waiting, stop_io);
        let mut outcome = RoomControllerOutcome::Silent;
        // The legs whose speakers open, and what gives each of them up when its member
        // leaves first, by its connection.
        let mut openings = FuturesUnordered::new();
        let mut opening_legs: HashMap<usize, CancellationToken> = HashMap::new();

        loop {
            select! {
                biased;

                _ = end_sessions.cancelled() => {
                    break;
                }
                _ = operation.cancelled() => {
                    break;
                }
                Some(error) = stream_error_receiver.recv() => {
                    // A leg can fail while its member leaves or reconnects.
                    if error.is_retired() {
                        info!(event = "room_retired_stream_error_ignored", ?error);
                        continue;
                    }
                    let message = CallEndMessage::from_stream_error(&error).into_string();
                    let remote_reason = error.remote_reason();
                    // Each installed handshake owns the framed control writer, so terminal
                    // commands preserve control-stream ordering without opening a new stream.
                    for (connection_id, room_connection) in connections.iter() {
                        if room_connection
                            .terminal_sender
                            .send(RoomControl::Goodbye(remote_reason))
                            .is_err()
                        {
                            warn!(
                                event = "room_audio_error_goodbye_signal_failed",
                                connection.id = connection_id
                            );
                        }
                    }
                    outcome = RoomControllerOutcome::Notify { message };
                    break;
                }
                message = receiver.recv() => {
                    match message {
                        Some(RoomMessage::Join {
                            connection,
                            state,
                            session_id,
                            terminal_sender,
                            admission_sender,
                        }) => {
                            let admission = Admission(Some(admission_sender));
                            let current = select! {
                                _ = end_sessions.cancelled() => break,
                                _ = operation.cancelled() => break,
                                current = self.sessions.is_current(state.peer, session_id) => current,
                            };
                            if !current {
                                continue;
                            }

                            let connection_id = connection.stable_id();
                            info!(
                                event = "room_join_received",
                                peer.id = %state.peer,
                                connection.id = connection_id,
                            );

                            if connections.contains_key(&connection_id)
                                || opening_legs.contains_key(&connection_id)
                            {
                                warn!(
                                    event = "room_duplicate_join_same_connection",
                                    peer.id = %state.peer,
                                    connection.id = connection_id
                                );
                                continue;
                            }

                            let given_up = CancellationToken::new();
                            opening_legs.insert(connection_id, given_up.clone());
                            let leg = OpeningLeg {
                                connection,
                                state,
                                session_id,
                                terminal_sender,
                                admission,
                                given_up,
                            };
                            let stream_errors = stream_error_sender.clone();
                            openings.push(self.open_speaker(leg, &statistics_state, stream_errors));
                        }
                        Some(RoomMessage::Leave {
                            peer,
                            connection_id,
                        }) => {
                            // The member left before its speaker had opened.
                            if let Some(given_up) = opening_legs.remove(&connection_id) {
                                given_up.cancel();
                                continue;
                            }
                            match peer_connections.get(&peer).copied() {
                                Some(active_connection_id)
                                    if active_connection_id == connection_id =>
                                {
                                    if self.teardown_pending() {
                                        break;
                                    }
                                    self.observe(CallState::RoomLeave(peer.to_string()), stop_io);
                                    peer_connections.remove(&peer);
                                    match retire_leg(
                                        connections,
                                        &connection_sender,
                                        connection_id,
                                        "leave",
                                        None,
                                    )
                                    .await
                                    {
                                        Ok(true) => info!(
                                            event = "room_connection_cleaned_up",
                                            peer.id = %peer,
                                            connection.id = connection_id
                                        ),
                                        Ok(false) => {}
                                        Err(error) => {
                                            *terminal_error = Some(error);
                                            outcome = RoomControllerOutcome::generic_terminal();
                                            break;
                                        }
                                    }
                                }
                                Some(active_connection_id) => {
                                    warn!(
                                        event = "room_leave_stale_connection",
                                        peer.id = %peer,
                                        leave.connection.id = connection_id,
                                        active.connection.id = active_connection_id
                                    );
                                }
                                None => {
                                    warn!(
                                        event = "room_leave_without_connection",
                                        peer.id = %peer,
                                        connection.id = connection_id
                                    );
                                }
                            }
                        }
                        None => {
                            warn!(event = "room_controller_channel_closed_unexpectedly");
                            outcome = RoomControllerOutcome::generic_terminal();
                            break;
                        }
                    }
                }
                // A speaker can take seconds to open, and the room goes on meanwhile.
                Some((leg, speaker)) = openings.next() => {
                    let OpeningLeg {
                        connection,
                        state,
                        session_id,
                        terminal_sender,
                        admission,
                        given_up,
                    } = leg;
                    // Its member left, which the speaker can have opened ahead of. The
                    // entry of its connection is gone then, or is the member's next leg.
                    let Some(speaker) = speaker.filter(|_| !given_up.is_cancelled()) else {
                        continue;
                    };
                    let connection_id = connection.stable_id();
                    opening_legs.remove(&connection_id);
                    let mut helper = match speaker {
                        Ok(helper) => helper,
                        Err(error) => {
                            let reason = GoodbyeReason::AudioDeviceError;
                            for (installed_connection_id, room_connection) in connections.iter() {
                                if room_connection
                                    .terminal_sender
                                    .send(RoomControl::Goodbye(reason))
                                    .is_err()
                                {
                                    warn!(
                                        event = "room_audio_error_goodbye_signal_failed",
                                        connection.id = installed_connection_id
                                    );
                                }
                            }
                            let message = CallEndMessage::from_error(&error).into_string();
                            *terminal_error = Some(error);
                            outcome = RoomControllerOutcome::Notify { message };
                            break;
                        }
                    };
                    // Another session can have replaced this one while its speaker opened.
                    let current = select! {
                        _ = end_sessions.cancelled() => break,
                        _ = operation.cancelled() => break,
                        current = self.sessions.is_current(state.peer, session_id) => current,
                    };
                    if !current {
                        info!(
                            event = "room_join_replaced_during_setup",
                            peer.id = %state.peer,
                            connection.id = connection_id
                        );
                        continue;
                    }
                    let first = connections.is_empty();
                    if first && self.teardown_pending() {
                        break;
                    }
                    // The session can have given the join up. Nothing of the leg exists
                    // yet, so that the frontend hears of no member that is not there.
                    if !admission.admit() {
                        info!(
                            event = "room_admission_not_taken",
                            peer.id = %state.peer,
                            connection.id = connection_id
                        );
                        connection.close(VarInt::from_u32(0), b"admission canceled");
                        continue;
                    }
                    if first {
                        statistics.connected();
                        self.observe(CallState::Connected, stop_io);
                    }
                    connection_sender.push(connection.clone());
                    let leg = next_leg;
                    next_leg += 1;
                    let completion_tx = output_completion_tx.clone();
                    let output_sender = helper.sender();
                    let output_connection = connection.clone();
                    let output_stop_io = stop_io.child_token();
                    let output_cancel = output_stop_io.clone();
                    let output_loss = statistics_state.loss.clone();
                    let output_sample_rate = state.remote_configuration.sample_rate;
                    let handle = spawn_task(async move {
                        let result = audio_output(
                            output_sender,
                            output_connection,
                            output_stop_io,
                            output_loss,
                            output_sample_rate,
                        )
                        .await;
                        let _ = completion_tx.send((connection_id, leg, result));
                        Ok(())
                    });

                    connections.insert(
                        connection_id,
                        RoomConnection {
                            connection,
                            leg,
                            _output: helper,
                            handle,
                            cancel: output_cancel,
                            terminal_sender,
                        },
                    );
                    let previous_connection_id = peer_connections.insert(state.peer, connection_id);
                    if let Some(old_connection_id) =
                        previous_connection_id.filter(|old| *old != connection_id)
                    {
                        match retire_leg(
                            connections,
                            &connection_sender,
                            old_connection_id,
                            "replacement",
                            Some(b"replaced"),
                        )
                        .await
                        {
                            Ok(true) => info!(
                                event = "room_duplicate_join_replacing_connection",
                                peer.id = %state.peer,
                                old.connection.id = old_connection_id,
                                new.connection.id = connection_id
                            ),
                            Ok(false) => {}
                            Err(error) => {
                                *terminal_error = Some(error);
                                outcome = RoomControllerOutcome::generic_terminal();
                                break;
                            }
                        }
                    }
                    if self.teardown_pending() {
                        break;
                    }
                    self.observe(CallState::RoomJoin(state.peer.to_string()), stop_io);
                }
                _ = end_call.notified() => {
                    info!(event = "room_call_ended_signal");
                    break;
                }
                completion = output_completion_rx.recv() => {
                    if let Some((connection_id, leg, result)) = completion {
                        // A leg that was taken out reports its end later, by which time
                        // its member may have rejoined on the same connection.
                        if connections
                            .get(&connection_id)
                            .is_none_or(|current| current.leg != leg)
                        {
                            continue;
                        }
                        match retire_leg(
                            connections,
                            &connection_sender,
                            connection_id,
                            "completion",
                            None,
                        )
                        .await
                        {
                            Ok(true) => info!(
                                event = "room_output_completed",
                                connection.id = connection_id,
                                completion.classification = if result.is_ok() { "clean" } else { "error" },
                            ),
                            Ok(false) => {}
                            Err(error) => {
                                *terminal_error = Some(error);
                                outcome = RoomControllerOutcome::generic_terminal();
                                break;
                            }
                        }
                    }
                }
                result = &mut input_done_rx => {
                    match result {
                        Ok(Ok(())) => warn!(event = "room_input_stopped_unexpectedly"),
                        Ok(Err(error)) => {
                            warn!(event = "room_input_closed_unexpectedly", ?error);
                        }
                        Err(_) => warn!(event = "room_input_join_failed_unexpectedly"),
                    }
                    outcome = RoomControllerOutcome::generic_terminal();
                    break;
                }
            }
        }

        outcome
    }

    /// Opens the speaker of `leg`, or resolves without one once the leg is given up.
    async fn open_speaker(
        &self,
        leg: OpeningLeg,
        statistics_state: &StatisticsCollectorState,
        stream_errors: UnboundedSender<AudioStreamError>,
    ) -> (OpeningLeg, Option<Result<OutputHelper<H::OutputStream>>>) {
        let opening = self.devices.setup_output(
            leg.state.peer,
            leg.state.remote_configuration.sample_rate as f64,
            true,
            statistics_state,
            self.end_call.clone(),
            stream_errors,
        );
        let speaker = select! {
            biased;
            _ = leg.given_up.cancelled() => None,
            speaker = opening => Some(speaker),
        };
        (leg, speaker)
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

/// A member's leg from its join until its speaker is open.
struct OpeningLeg {
    connection: Connection,
    state: EarlyCallState,
    session_id: Uuid,
    terminal_sender: UnboundedSender<RoomControl>,
    admission: Admission,
    /// Cancelled when the member leaves first. The leave can come after the speaker has
    /// opened, so whoever takes the speaker looks at this too.
    given_up: CancellationToken,
}

/// The answer a member's join waits for, which is a refusal unless the room admits the leg.
struct Admission(Option<oneshot::Sender<RoomJoinAdmission>>);

impl Admission {
    /// Returns whether the member's session took the admission.
    fn admit(mut self) -> bool {
        let answer = self.0.take();
        answer.is_some_and(|answer| answer.send(RoomJoinAdmission::Admitted).is_ok())
    }
}

impl Drop for Admission {
    fn drop(&mut self) {
        if let Some(answer) = self.0.take() {
            _ = answer.send(RoomJoinAdmission::Aborted);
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
pub(super) mod tests {
    use super::*;
    use crate::internal::TelepathyHandle;
    use crate::internal::call::slot::CallSlotState;
    use crate::internal::directory::DirectoryHandle;
    use crate::internal::media::{CapturePlan, EarlyCallState};
    use crate::internal::session::SessionState;
    use crate::internal::video::VideoSessions;
    use crate::internal::video::call::tests::iroh_pair;
    use crate::overlay::Overlay;
    use crate::types::{CodecConfig, CoreEvent, NetworkConfig, ScreenshareConfig};
    use iroh::Endpoint;
    use iroh::endpoint::ConnectionError;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize},
    };
    use std::time::Duration;
    use telepathy_audio::devices::{AudioDeviceList, DeviceError, MockAudioInput, MockAudioOutput};
    use telepathy_audio::internal::traits::{AudioInput, AudioOutput};
    use telepathy_audio::io::StreamErrorCallback;
    use telepathy_audio::{CpalError, CpalErrorKind};
    use tokio::sync::mpsc::{Sender, UnboundedReceiver};

    /// Devices whose failures the test decides.
    #[derive(Clone, Default)]
    pub(in crate::internal::room) struct Studio {
        microphone_panics: Arc<AtomicBool>,
        pub(in crate::internal::room) microphones_opened: Arc<AtomicUsize>,
        pub(in crate::internal::room) microphones_in_use: Arc<AtomicUsize>,
        speaker_missing: Arc<AtomicBool>,
        speaker_panics: Arc<AtomicBool>,
        /// The error callbacks of all speakers, the oldest first.
        speakers: Arc<Mutex<Vec<StreamErrorCallback>>>,
        speakers_in_use: Arc<AtomicUsize>,
    }

    impl Studio {
        /// How many speakers were opened, and how many of them are open.
        fn speakers_open(&self) -> (usize, usize) {
            let opened = self.speakers.lock().unwrap().len();
            (opened, self.speakers_in_use.load(Relaxed))
        }

        fn unplug_speaker(&self, index: usize) {
            let error = CpalError::with_message(CpalErrorKind::DeviceNotAvailable, "unplugged");
            self.speakers.lock().unwrap()[index](error);
        }
    }

    impl AudioHost for Studio {
        type InputStream = InUse;
        type OutputStream = InUse;

        fn list_all_devices(&self) -> std::result::Result<AudioDeviceList, DeviceError> {
            Err(DeviceError::NoOutputDevice)
        }

        fn input_sample_rate(&self, _: Option<&str>) -> std::result::Result<u32, DeviceError> {
            Ok(48_000)
        }

        fn open_input(
            &self,
            _: Option<&str>,
            _: Option<StreamErrorCallback>,
        ) -> std::result::Result<(impl AudioInput + Send + 'static, u32, InUse), DeviceError>
        {
            assert!(!self.microphone_panics.load(Relaxed), "the driver failed");
            self.microphones_opened.fetch_add(1, Relaxed);
            let stream = InUse::new(&self.microphones_in_use);
            Ok((MockAudioInput::default(), 48_000, stream))
        }

        fn open_output(
            &self,
            _: Option<&str>,
            on_error: Option<StreamErrorCallback>,
        ) -> std::result::Result<(impl AudioOutput + Send + 'static, u32, InUse), DeviceError>
        {
            assert!(!self.speaker_panics.load(Relaxed), "the driver failed");
            if self.speaker_missing.load(Relaxed) {
                return Err(DeviceError::NoOutputDevice);
            }
            self.speakers.lock().unwrap().extend(on_error);
            let stream = InUse::new(&self.speakers_in_use);
            Ok((MockAudioOutput, 48_000, stream))
        }
    }

    /// Counts the open streams of one kind.
    pub(in crate::internal::room) struct InUse(Arc<AtomicUsize>);

    impl InUse {
        fn new(streams: &Arc<AtomicUsize>) -> Self {
            streams.fetch_add(1, Relaxed);
            Self(Arc::clone(streams))
        }
    }

    impl Drop for InUse {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Relaxed);
        }
    }

    /// A member with a session, whose handshake the test plays.
    pub(in crate::internal::room) struct Member {
        pub(in crate::internal::room) id: PublicKey,
        session: Arc<SessionState>,
        theirs: Connection,
        pub(in crate::internal::room) ours: Connection,
        _endpoints: (Endpoint, Endpoint),
    }

    impl Member {
        pub(in crate::internal::room) async fn new() -> Self {
            let (client, server, theirs, ours) = iroh_pair().await;
            Self {
                id: client.id(),
                session: Arc::new(SessionState::new(VideoSessions::new(
                    String::new(),
                    unbounded_channel().0,
                ))),
                theirs,
                ours,
                _endpoints: (client, server),
            }
        }
    }

    /// The handshake's side of a leg.
    struct Leg {
        controls: UnboundedReceiver<RoomControl>,
        admission: oneshot::Receiver<RoomJoinAdmission>,
    }

    impl Leg {
        async fn admitted(mut self) -> UnboundedReceiver<RoomControl> {
            let admission = timeout(Duration::from_secs(5), &mut self.admission).await;
            assert_eq!(admission.unwrap(), Ok(RoomJoinAdmission::Admitted));
            self.controls
        }

        async fn refused(mut self) {
            let admission = timeout(Duration::from_secs(5), &mut self.admission).await;
            assert_eq!(admission.unwrap(), Ok(RoomJoinAdmission::Aborted));
        }
    }

    /// A joined room.
    struct Room {
        handle: TelepathyHandle<Studio>,
        states: Arc<Mutex<Vec<String>>>,
        operation: CancellationToken,
        controller: Sender<RoomMessage>,
        capture: Arc<CapturePlan>,
    }

    impl Room {
        async fn open(studio: &Studio, members: &[Member]) -> Self {
            Self::open_with(studio, members, |_| {}).await
        }

        /// The frontend runs `on_state` when it hears a state.
        async fn open_with(
            studio: &Studio,
            members: &[Member],
            on_state: impl Fn(&CallState) + Send + Sync + 'static,
        ) -> Self {
            let states = Arc::new(Mutex::new(Vec::new()));
            let handle = handle(studio, &states, on_state);
            let (directory, task) =
                DirectoryHandle::new(handle.call_slot.clone(), Arc::clone(&handle.audio));
            tokio::spawn(task.run());
            handle
                .directories
                .install(&directory, members[0].ours.remote_id());
            for member in members {
                let scopes = [(); 3].map(|()| CancellationToken::new());
                let session = Arc::clone(&member.session);
                directory.admit(member.id, session, true, scopes).await;
            }
            let operation = CancellationToken::new();
            let ids = members.iter().map(|member| member.id.to_string()).collect();
            handle.room_joins.join(ids, &operation).await.unwrap();
            let first = &members[0].id;
            let room = handle.rooms.active_for(first).await.unwrap();
            let published = handle.rooms.await_handshake(&operation, first, room).await;
            let (controller, _) = published.unwrap().unwrap();
            let owner = handle.call_slot.snapshot().id();
            let capture = handle.devices.plan_room_capture(owner).await.unwrap();
            Self {
                handle,
                states,
                operation,
                controller,
                capture,
            }
        }

        async fn join(&self, member: &Member) -> Leg {
            let (admission_sender, admission) = oneshot::channel();
            let (terminal_sender, controls) = unbounded_channel();
            self.send_join(member, terminal_sender, admission_sender)
                .await;
            Leg {
                controls,
                admission,
            }
        }

        async fn send_join(
            &self,
            member: &Member,
            terminal_sender: UnboundedSender<RoomControl>,
            admission_sender: oneshot::Sender<RoomJoinAdmission>,
        ) {
            let message = self.join_of(member, terminal_sender, admission_sender);
            self.controller.send(message).await.unwrap();
        }

        fn join_of(
            &self,
            member: &Member,
            terminal_sender: UnboundedSender<RoomControl>,
            admission_sender: oneshot::Sender<RoomJoinAdmission>,
        ) -> RoomMessage {
            RoomMessage::Join {
                connection: member.ours.clone(),
                state: EarlyCallState {
                    peer: member.id,
                    capture: self.capture.clone(),
                    remote_configuration: self.capture.header().clone(),
                },
                session_id: member.session.id(),
                terminal_sender,
                admission_sender,
            }
        }

        /// A speaker that is open already. Its close runs on the device thread behind
        /// the speakers that the room has asked for by then, so that once it has closed,
        /// their openings are complete.
        async fn earlier_stream(&self, member: &Member) -> OutputHelper<InUse> {
            let levels = StatisticsCollectorState::new(None);
            let (end, errors) = (Arc::default(), unbounded_channel().0);
            let opening = self
                .handle
                .devices
                .setup_output(member.id, 48_000.0, true, &levels, end, errors);
            opening.await.unwrap()
        }

        /// Like [`Self::join`], without giving the controller a turn.
        fn queue_join(&self, member: &Member) -> Leg {
            let (admission_sender, admission) = oneshot::channel();
            let (terminal_sender, controls) = unbounded_channel();
            let message = self.join_of(member, terminal_sender, admission_sender);
            self.controller.try_send(message).ok().unwrap();
            Leg {
                controls,
                admission,
            }
        }

        async fn leave(&self, member: &Member) {
            self.controller.send(leave_of(member)).await.unwrap();
        }

        /// Like [`Self::leave`], without giving the controller a turn.
        fn queue_leave(&self, member: &Member) {
            self.controller.try_send(leave_of(member)).ok().unwrap();
        }

        fn heard(&self) -> Vec<String> {
            self.states.lock().unwrap().clone()
        }

        /// The frontend hears why the room ended, and a call can start again.
        async fn ended_with(&self, reason: &str) {
            wait_until("the room to end", || self.is_over()).await;
            self.handle.events.flush_invocations().await;
            let heard = self.heard();
            let ends = heard.iter().filter(|state| state.starts_with("CallEnded"));
            let expected = format!("{:?}", CallState::CallEnded(reason.into(), false));
            assert_eq!(ends.collect::<Vec<_>>(), [&expected]);
        }

        fn is_over(&self) -> bool {
            self.handle.call_slot.current() == CallSlotState::Idle
        }
    }

    pub(in crate::internal::room) fn handle(
        studio: &Studio,
        states: &Arc<Mutex<Vec<String>>>,
        on_state: impl Fn(&CallState) + Send + Sync + 'static,
    ) -> TelepathyHandle<Studio> {
        let states = Arc::clone(states);
        TelepathyHandle::new(
            studio.clone(),
            &NetworkConfig::default(),
            &ScreenshareConfig::default(),
            &Overlay::default(),
            &CodecConfig::new(false, false, 5.0),
            Arc::new(move |event| {
                if let CoreEvent::Call { state, .. } = event {
                    on_state(&state);
                    states.lock().unwrap().push(format!("{state:?}"));
                }
                Box::pin(async { Ok(()) })
            }),
        )
    }

    pub(in crate::internal::room) async fn wait_until(what: &str, done: impl Fn() -> bool) {
        let waiting = async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let waited = timeout(Duration::from_secs(5), waiting).await;
        waited.unwrap_or_else(|_| panic!("timed out waiting for {what}"));
    }

    fn leave_of(member: &Member) -> RoomMessage {
        RoomMessage::Leave {
            peer: member.id,
            connection_id: member.ours.stable_id(),
        }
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
}
