//! One controller owns a room generation from input setup through teardown.
use super::{
    ROOM_TASK_JOIN_TIMEOUT, RoomController, RoomTaskOutcome, abort_room_task,
    join_room_io_tasks_bounded, join_room_task_bounded, record_room_terminal_error, timeout,
};
use crate::internal::Result;
use crate::internal::callbacks::{CoreCallbacks, deliver_callback_against_teardown};
use crate::internal::error::{CALL_END_GENERIC, CallEndMessage, Error};
#[cfg(target_os = "ios")]
use crate::internal::media::audio::{configure_audio_session, deactivate_audio_session};
use crate::internal::media::connections::{
    DynamicConnection, SharedConnections, audio_input, audio_output,
};
use crate::internal::media::{
    StatisticsCollectorState, audio::OutputHelper, statistics::statistics_collector,
};
use crate::internal::messages::{GoodbyeReason, RoomControl, RoomJoinAdmission, RoomMessage};
use crate::internal::runtime::{JoinHandle, spawn_task};
use crate::overlay::CONNECTED;
use crate::types::CallState;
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
    _output: OutputHelper<O>,
    handle: JoinHandle<Result<()>>,
    cancel: CancellationToken,
    terminal_sender: UnboundedSender<RoomControl>,
}

/// Resource-owning tasks registered before each cancellable wait.
struct RoomWorkers<O> {
    input_handle: Option<JoinHandle<Result<()>>>,
    connections: HashMap<usize, RoomConnection<O>>,
    statistics_handle: Option<JoinHandle<()>>,
    terminal_error: Option<Error>,
}

#[derive(Clone, PartialEq, Eq)]
enum RoomControllerOutcome {
    Silent,
    /// Terminal room observation. The `message` is delivered to the frontend
    /// from the outer controller task AFTER `cleanup_room_controller` has
    /// released `room_state` and the call slot, so a stalled Dart callback
    /// cannot wedge backend ownership.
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

    fn into_message(self) -> Option<String> {
        match self {
            RoomControllerOutcome::Silent => None,
            RoomControllerOutcome::Notify { message } => Some(message),
        }
    }
}

impl<C, H> RoomController<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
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
        self.cleanup_room_controller(&stop_io, workers).await;
        let _ = completion.send(());
        if let Some(message) = outcome.into_message() {
            self.callbacks
                .call_state(CallState::CallEnded(message, false))
                .await;
        }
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
        // on ios the audio session must be configured
        #[cfg(target_os = "ios")]
        configure_audio_session();

        // moves sockets to audio_input
        let connection_sender = SharedConnections::default();
        // shared statistics
        let statistics_state = StatisticsCollectorState::new(None);
        // tracks connection state for peers keyed by transport stable id
        let connections = &mut workers.connections;
        let mut peer_connections: HashMap<PublicKey, usize> = HashMap::new();
        let (stream_error_sender, mut stream_error_receiver) = unbounded_channel();
        let mut stream_errors_open = true;
        let terminal_error = &mut workers.terminal_error;
        // Completion channel for per-peer output tasks. Each spawned
        // `audio_output` signals its `connection_id` here on return so the
        // controller can remove the entry promptly instead of leaving the
        // handle dormant in the map.
        let (output_completion_tx, mut output_completion_rx) =
            unbounded_channel::<(usize, Result<()>)>();
        // Input task completion channel. The spawned input wrapper reports its
        // outcome here; a dropped sender (task panic before send) surfaces as
        // `RecvError`, letting the controller react to panics as well as clean
        // returns without polling the `JoinHandle` directly.
        let (input_done_tx, mut input_done_rx) = oneshot::channel::<Result<()>>();

        let mut input_helper = match select! {
            _ = end_sessions.cancelled() => return RoomControllerOutcome::Silent,
            _ = operation.cancelled() => return RoomControllerOutcome::Silent,
            result = self.devices.setup_input(
                (true, true, 5_f32), // hard coded room codec options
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

        workers.statistics_handle = Some(spawn_task(statistics_collector(
            statistics_state.clone(),
            self.callbacks.statistics_callback(),
            stop_io.clone(),
            self.devices.controls.efficiency_mode.load(Relaxed),
            self.devices.controls.statistics_paused.clone(),
        )));

        // kick the UI out of connecting mode
        if end_sessions.is_cancelled() || operation.is_cancelled() {
            return RoomControllerOutcome::Silent;
        }
        // Frontend callback delivery must not block authoritative teardown.
        // If teardown is signaled while the Waiting observation is pending,
        // abandon it and proceed straight to clean up so the call slot and
        // room_state are released; otherwise the local hangup is consumed
        // here and the controller never exits.
        if !deliver_callback_against_teardown(
            end_call,
            &[end_sessions, operation],
            self.callbacks.call_state(CallState::Waiting),
        )
        .await
        {
            return RoomControllerOutcome::Silent;
        }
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
                            if connections.is_empty() {
                                CONNECTED.store(true, Relaxed);
                                // Frontend callback delivery must not block authoritative
                                // teardown; abandon Connected and break to cleanup.
                                if !deliver_callback_against_teardown(
                                    end_call,
                                    &[end_sessions, operation],
                                    self.callbacks.call_state(CallState::Connected),
                                )
                                .await
                                {
                                    let _ = admission_sender.send(RoomJoinAdmission::Aborted);
                                    break;
                                }
                            }
                            connection_sender.push(connection.clone());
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
                                let _ = completion_tx.send((connection_id, result));
                                Ok(())
                            });

                            connections.insert(
                                connection_id,
                                RoomConnection {
                                    connection,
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
                                if let Some(mut installed) = connections.remove(&connection_id) {
                                    connection_sender.remove(&installed.connection);
                                    installed.cancel.cancel();
                                    installed
                                        .connection
                                        .close(VarInt::from_u32(0), b"admission canceled");
                                    match join_room_task_bounded(
                                        &mut installed.handle,
                                        "room_output",
                                        "admission",
                                    )
                                    .await
                                    {
                                        RoomTaskOutcome::PeerLocal => {}
                                        RoomTaskOutcome::Terminal(error) => {
                                            *terminal_error = Some(error);
                                            outcome = RoomControllerOutcome::generic_terminal();
                                            break;
                                        }
                                    }
                                }
                                continue;
                            }
                            if let Some(old_connection_id) = previous_connection_id
                                && old_connection_id != connection_id
                                && let Some(old_connection) = connections.remove(&old_connection_id)
                            {
                                info!(
                                    event = "room_duplicate_join_replacing_connection",
                                    peer.id = %state.peer,
                                    old.connection.id = old_connection_id,
                                    new.connection.id = connection_id
                                );
                                connection_sender.remove(&old_connection.connection);
                                old_connection.cancel.cancel();
                                old_connection
                                    .connection
                                    .close(VarInt::from_u32(0), b"replaced");
                                let mut old_handle = old_connection.handle;
                                match join_room_task_bounded(
                                    &mut old_handle,
                                    "room_output",
                                    "replacement",
                                )
                                .await
                                {
                                    RoomTaskOutcome::PeerLocal => {}
                                    RoomTaskOutcome::Terminal(error) => {
                                        *terminal_error = Some(error);
                                        outcome = RoomControllerOutcome::generic_terminal();
                                        break;
                                    }
                                }
                            }
                            // Frontend callback delivery must not block authoritative
                            // teardown; abandon RoomJoin and break to cleanup.
                            if !deliver_callback_against_teardown(
                                end_call,
                                &[end_sessions, operation],
                                self.callbacks
                                    .call_state(CallState::RoomJoin(state.peer.to_string())),
                            )
                            .await
                            {
                                break;
                            }
                        }
                        Some(RoomMessage::Leave {
                            peer,
                            connection_id,
                        }) => {
                            match peer_connections.get(&peer).copied() {
                                Some(active_connection_id)
                                    if active_connection_id == connection_id =>
                                {
                                    // Frontend callback delivery must not block authoritative
                                    // teardown; abandon RoomLeave and break to cleanup.
                                    if !deliver_callback_against_teardown(
                                        end_call,
                                        &[end_sessions, operation],
                                        self.callbacks
                                            .call_state(CallState::RoomLeave(peer.to_string())),
                                    )
                                    .await
                                    {
                                        break;
                                    }
                                    peer_connections.remove(&peer);
                                    if let Some(connection) = connections.remove(&connection_id) {
                                        connection_sender.remove(&connection.connection);
                                        connection.cancel.cancel();
                                        let mut handle = connection.handle;
                                        match join_room_task_bounded(
                                            &mut handle,
                                            "room_output",
                                            "leave",
                                        )
                                        .await
                                        {
                                            RoomTaskOutcome::PeerLocal => {}
                                            RoomTaskOutcome::Terminal(error) => {
                                                *terminal_error = Some(error);
                                                outcome = RoomControllerOutcome::generic_terminal();
                                                break;
                                            }
                                        }
                                        info!(
                                            event = "room_connection_cleaned_up",
                                            peer.id = %peer,
                                            connection.id = connection_id
                                        );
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
                    if let Some((connection_id, result)) = completion
                        && let Some(connection) = connections.remove(&connection_id)
                    {
                        connection_sender.remove(&connection.connection);
                        let mut handle = connection.handle;
                        match join_room_task_bounded(
                            &mut handle,
                            "room_output",
                            "completion",
                        )
                        .await
                        {
                            RoomTaskOutcome::PeerLocal => {
                                let classification = match &result {
                                    Ok(()) => "clean",
                                    Err(_) => "error",
                                };
                                info!(
                                    event = "room_output_completed",
                                    connection.id = connection_id,
                                    completion.classification = classification,
                                );
                            }
                            RoomTaskOutcome::Terminal(error) => {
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

    async fn cleanup_room_controller(
        &self,
        stop_io: &CancellationToken,
        workers: RoomWorkers<H::OutputStream>,
    ) {
        let RoomWorkers {
            input_handle,
            connections,
            statistics_handle,
            terminal_error,
        } = workers;
        debug!(event = "room_processing_teardown_start");
        self.end_sessions.cancel();
        #[cfg(target_os = "ios")]
        deactivate_audio_session();
        #[cfg(target_family = "wasm")]
        {
            self.devices.clear_web_input().await;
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
        if let Err(error) = self
            .rooms
            .finish(self.identity.generation, self.room_owner)
            .await
        {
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
