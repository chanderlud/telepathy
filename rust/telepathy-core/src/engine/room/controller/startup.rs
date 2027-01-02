use super::{RoomControllerOutcome, RoomWorkers, StartedRoom};
use crate::engine::Result;
use crate::engine::error::CallEndMessage;
use crate::engine::media::connections::{DynamicConnection, SharedConnections, audio_input};
use crate::engine::media::statistics::{RoomStatistics, statistics_collector};
use crate::engine::media::{Encoding, StatisticsCollectorState};
use crate::engine::room::RoomController;
use crate::engine::runtime::spawn_task;
use std::sync::atomic::Ordering::Relaxed;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::{mpsc::unbounded_channel, oneshot};
use tokio_util::sync::CancellationToken;

impl<H> RoomController<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Opens the microphone and starts the tasks of the room once it is published. `Err`
    /// is the outcome of a room that ended before that.
    pub(super) async fn start(
        &self,
        ready_sender: oneshot::Sender<bool>,
        publication_receiver: oneshot::Receiver<()>,
        stop_io: &CancellationToken,
        workers: &mut RoomWorkers<H::OutputStream>,
    ) -> std::result::Result<StartedRoom<H::InputStream>, RoomControllerOutcome> {
        let end_sessions = &self.end_sessions;
        let operation = &self.operation;
        let end_call = &self.end_call;
        if end_sessions.is_cancelled() || operation.is_cancelled() {
            return Err(RoomControllerOutcome::Silent);
        }
        let activated = select! {
            _ = end_sessions.cancelled() => return Err(RoomControllerOutcome::Silent),
            _ = operation.cancelled() => return Err(RoomControllerOutcome::Silent),
            activated = self.devices.activate_session() => activated,
        };
        match activated {
            Ok(audio_session) => workers.audio_session = Some(audio_session),
            Err(error) => {
                drop(ready_sender);
                let message = CallEndMessage::from_error(&error).into_string();
                workers.terminal_error = Some(error);
                return Err(RoomControllerOutcome::Notify { message });
            }
        }

        let connection_sender = SharedConnections::default();
        let room_statistics = RoomStatistics::default();
        let statistics_state = StatisticsCollectorState::for_room(room_statistics.clone());
        let (stream_error_sender, mut stream_error_receiver) = unbounded_channel();
        let terminal_error = &mut workers.terminal_error;
        // The input task reports its outcome here. A dropped sender means that the task
        // panicked.
        let (input_done_tx, input_done_rx) = oneshot::channel::<Result<()>>();

        let input_helper = match select! {
            _ = end_sessions.cancelled() => return Err(RoomControllerOutcome::Silent),
            _ = operation.cancelled() => return Err(RoomControllerOutcome::Silent),
            result = self.devices.setup_input(
                self.room_owner,
                Encoding::Room(self.capture.codec_options()),
                self.capture.header().sample_rate,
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
                return Err(RoomControllerOutcome::Notify { message });
            }
        };

        // An input callback can fail synchronously from `open_input`. Preserve
        // that error until RoomState publication has completed.
        let pending_stream_error = stream_error_receiver.try_recv().ok();
        if ready_sender.send(pending_stream_error.is_some()).is_err() {
            return Err(RoomControllerOutcome::Silent);
        }
        let publication_received = select! {
            _ = end_sessions.cancelled() => false,
            _ = operation.cancelled() => false,
            result = publication_receiver => result.is_ok(),
        };
        if !publication_received {
            return Err(RoomControllerOutcome::Silent);
        }

        if let Some(error) = pending_stream_error {
            let message = CallEndMessage::from_stream_error(&error).into_string();
            *terminal_error = Some(error.into_error_kind().into());
            return Err(RoomControllerOutcome::Notify { message });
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

        Ok(StartedRoom {
            connection_sender,
            room_statistics,
            statistics_state,
            stream_error_sender,
            stream_error_receiver,
            input_done_rx,
            input_helper,
            statistics,
        })
    }
}
