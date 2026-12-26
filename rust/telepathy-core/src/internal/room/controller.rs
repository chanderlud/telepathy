//! One controller owns a room generation from input setup through teardown.
use super::{
    ROOM_TASK_JOIN_TIMEOUT, RoomController, RoomTaskOutcome, join_room_io_tasks_bounded,
    join_room_task_bounded, record_room_terminal_error, timeout,
};
use crate::internal::Result;
use crate::internal::call::slot::EndNotice;
use crate::internal::error::{CALL_END_GENERIC, CallEndMessage, Error};
use crate::internal::frontend_events::Observation;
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
use futures_util::FutureExt;
use iroh::PublicKey;
use iroh::endpoint::{Connection, VarInt};
use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::Ordering::Relaxed;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::{
    mpsc::{Receiver, UnboundedSender, unbounded_channel},
    oneshot,
};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, instrument, warn};

struct RoomConnection<O> {
    connection: Connection,
    /// Tells this leg from an earlier one on the same connection, which a member that
    /// left the room and rejoined on its session had.
    leg: u64,
    _output: OutputHelper<O>,
    handle: JoinHandle<Result<()>>,
    cancel: CancellationToken,
    terminal_sender: UnboundedSender<RoomControl>,
}

/// Takes the leg `connection_id` out of the room and waits for its output task. With
/// a `close_reason` its connection is closed, which ends the member's session. Without
/// one the session stays, so the member can rejoin on it. Returns whether the room had
/// the leg, or the error of a task whose failure ends the room.
async fn retire_leg<O>(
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

/// Resource-owning tasks registered before each cancellable wait.
struct RoomWorkers<O> {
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
        let outcome = self
            .drive(
                receiver,
                ready_sender,
                publication_receiver,
                &stop_io,
                &mut workers,
            )
            .await;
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
        workers.audio_session = Some(AudioSession::activate());

        // moves sockets to audio_input
        let connection_sender = SharedConnections::default();
        // shared statistics
        let statistics_state = StatisticsCollectorState::new(None);
        // tracks connection state for peers keyed by transport stable id
        let connections = &mut workers.connections;
        // Numbers the legs, so an output task's completion retires only its own leg.
        let mut next_leg: u64 = 0;
        let mut peer_connections: HashMap<PublicKey, usize> = HashMap::new();
        let (stream_error_sender, mut stream_error_receiver) = unbounded_channel();
        let mut stream_errors_open = true;
        let terminal_error = &mut workers.terminal_error;
        // Completion channel for per-peer output tasks. Each spawned
        // `audio_output` signals its `connection_id` and leg here on return so
        // the controller can remove the entry promptly instead of leaving the
        // handle dormant in the map.
        let (output_completion_tx, mut output_completion_rx) =
            unbounded_channel::<(usize, u64, Result<()>)>();
        // Input task completion channel. The spawned input wrapper reports its
        // outcome here; a dropped sender (task panic before send) surfaces as
        // `RecvError`, letting the controller react to panics as well as clean
        // returns without polling the `JoinHandle` directly.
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
                // Terminal observation is delivered from the outer controller task
                // after `cleanup_room_controller` releases `room_state` and the
                // slot, so a stalled Dart callback cannot wedge backend ownership.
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
            // Report completion to the controller loop. If the loop has already
            // moved on (receiver dropped during teardown), this send fails
            // silently; the JoinHandle still resolves for cleanup to classify.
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

        // kick the UI out of connecting mode
        if end_sessions.is_cancelled() || operation.is_cancelled() {
            return RoomControllerOutcome::Silent;
        }
        if self.teardown_pending() {
            return RoomControllerOutcome::Silent;
        }
        self.observe(CallState::Waiting, stop_io);
        let mut outcome = RoomControllerOutcome::Silent;

        loop {
            select! {
                biased;

                _ = end_sessions.cancelled() => {
                    break;
                }
                _ = operation.cancelled() => {
                    break;
                }
                error = stream_error_receiver.recv(), if stream_errors_open => {
                    if let Some(error) = error {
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
                    stream_errors_open = false;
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
                            let current = select! {
                                _ = end_sessions.cancelled() => break,
                                _ = operation.cancelled() => break,
                                current = self.sessions.is_current(state.peer, session_id) => current,
                            };
                            if !current {
                                let _ = admission_sender.send(RoomJoinAdmission::Aborted);
                                continue;
                            }

                            let connection_id = connection.stable_id();
                            info!(
                                event = "room_join_received",
                                peer.id = %state.peer,
                                connection.id = connection_id,
                            );

                            if connections.contains_key(&connection_id) {
                                warn!(
                                    event = "room_duplicate_join_same_connection",
                                    peer.id = %state.peer,
                                    connection.id = connection_id
                                );
                                let _ = admission_sender.send(RoomJoinAdmission::Aborted);
                                continue;
                            }

                            let setup_output_result = select! {
                                result = self.devices.setup_output(
                                    state.peer,
                                    state.remote_configuration.sample_rate as f64,
                                    true,
                                    &statistics_state,
                                    end_call.clone(),
                                    stream_error_sender.clone(),
                                ) => result,
                                _ = end_sessions.cancelled() => {
                                    info!(event = "room_setup_output_interrupted_end_sessions", peer.id = %state.peer);
                                    let _ = admission_sender.send(RoomJoinAdmission::Aborted);
                                    break;
                                }
                                _ = operation.cancelled() => {
                                    info!(event = "room_setup_output_interrupted_operation", peer.id = %state.peer);
                                    let _ = admission_sender.send(RoomJoinAdmission::Aborted);
                                    break;
                                }
                            };
                            let mut helper = match setup_output_result {
                                Ok(helper) => helper,
                                Err(error) => {
                                    let _ = admission_sender.send(RoomJoinAdmission::Aborted);
                                    let reason = GoodbyeReason::AudioDeviceError;
                                    if terminal_sender.send(RoomControl::Goodbye(reason)).is_err() {
                                        warn!(
                                            event = "room_audio_error_goodbye_signal_failed",
                                            connection.id = connection_id
                                        );
                                    }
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
                                let _ = admission_sender.send(RoomJoinAdmission::Aborted);
                                continue;
                            }
                            if connections.is_empty() {
                                statistics.connected();
                                if self.teardown_pending() {
                                    let _ = admission_sender.send(RoomJoinAdmission::Aborted);
                                    break;
                                }
                                self.observe(CallState::Connected, stop_io);
                            }
                            connection_sender.push(connection.clone());
                            let leg = next_leg;
                            next_leg += 1;
                            // begin sending. The wrapper reports completion to
                            // `output_completion_rx` so the controller can
                            // retire the entry instead of leaving the handle
                            // dormant in the map. If the receiver was dropped
                            // (room tearing down), the send fails silently;
                            // the JoinHandle still resolves for cleanup.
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
                            if admission_sender
                                .send(RoomJoinAdmission::Admitted)
                                .is_err()
                            {
                                if let Some(previous_connection_id) = previous_connection_id {
                                    peer_connections.insert(state.peer, previous_connection_id);
                                } else {
                                    peer_connections.remove(&state.peer);
                                }
                                match retire_leg(
                                    connections,
                                    &connection_sender,
                                    connection_id,
                                    "admission",
                                    Some(b"admission canceled"),
                                )
                                .await
                                {
                                    Ok(_) => continue,
                                    Err(error) => {
                                        *terminal_error = Some(error);
                                        outcome = RoomControllerOutcome::generic_terminal();
                                        break;
                                    }
                                }
                            }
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
                        Some(RoomMessage::Leave {
                            peer,
                            connection_id,
                        }) => {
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

    /// Whether the room is ending: teardown has begun or a local hang-up is
    /// pending. A pending hang-up has stored its permit, which one poll consumes,
    /// so a caller that sees `true` must end the room. Checked before each
    /// observation, so the frontend never sees a room state after it hung up.
    fn teardown_pending(&self) -> bool {
        self.end_sessions.is_cancelled()
            || self.operation.is_cancelled()
            || self.end_call.notified().now_or_never().is_some()
    }

    /// Emits a non-terminal room observation without waiting for the frontend.
    /// It is abandoned when the controller's I/O stops, so an observation the
    /// frontend has not answered by teardown is never delivered late.
    fn observe(&self, state: CallState, stop_io: &CancellationToken) {
        self.events
            .emit_until(Observation::Call(self.room_owner, state), stop_io.clone());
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
        drop(audio_session);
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
