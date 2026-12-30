use super::{PendingRoomJoinGuard, RoomConnection, RoomControllerOutcome, RoomWorkers, retire_leg};
use crate::engine::Result;
use crate::engine::error::{AudioStreamError, CallEndMessage};
use crate::engine::media::EarlyCallState;
use crate::engine::media::connections::{
    DynamicConnection, SharedConnections, audio_input, audio_output,
};
use crate::engine::media::{
    StatisticsCollectorState, audio::OutputHelper, statistics::statistics_collector,
};
use crate::engine::messages::{GoodbyeReason, RoomControl, RoomJoinAdmission, RoomMessage};
use crate::engine::room::RoomController;
use crate::engine::runtime::spawn_task;
use crate::types::CallState;
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use iroh::PublicKey;
use iroh::endpoint::{Connection, VarInt};
use std::collections::HashMap;
use std::sync::atomic::Ordering::Relaxed;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::{
    mpsc::{Receiver, UnboundedSender, unbounded_channel},
    oneshot,
};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use uuid::Uuid;

impl<H> RoomController<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(super) async fn drive(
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
