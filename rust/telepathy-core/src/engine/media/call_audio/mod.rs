//! Audio for one direct call or audio test. Opens the device streams, runs the
//! network workers and the statistics collector, and stops and joins them as one.

use crate::engine::Result;
use crate::engine::call::slot::CallId;
use crate::engine::error::{AudioStreamError, Error};
use crate::engine::frontend_events::FrontendEvents;
use crate::engine::media::connections::{ConstConnection, audio_input, audio_output};
use crate::engine::media::devices::{
    AudioDevices, AudioSession, InputHelper, OutputHelper, loopback,
};
use crate::engine::media::statistics::{StatisticsReporter, statistics_collector};
use crate::engine::media::{EarlyCallState, Encoding, StatisticsCollectorState};
use crate::engine::runtime::{JoinHandle, spawn_task};
use crate::engine::session::SessionState;
use iroh::endpoint::Connection;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicU32, AtomicUsize};
use telepathy_audio::devices::AudioHost;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio_util::sync::{CancellationToken, DropGuard};
use tracing::{debug, error, info};

type NetworkWorker = JoinHandle<std::result::Result<(), Error>>;

/// The audio resources of one call.
pub(crate) struct CallAudio<H: AudioHost> {
    input: InputHelper<H::InputStream>,
    output: OutputHelper<H::OutputStream>,
    stream_errors: UnboundedReceiver<AudioStreamError>,
    loss: Arc<AtomicUsize>,
    sequence: Arc<AtomicU32>,
    remote_sample_rate: u32,
    statistics: JoinHandle<()>,
    reporter: StatisticsReporter,
    stop: CancellationToken,
    /// Ends the workers and the statistics of an audio test whose caller drops it.
    _stop_on_drop: DropGuard,
    network: Option<(NetworkWorker, NetworkWorker)>,
    session: AudioSession,
    devices: AudioDevices<H>,
}

impl<H: AudioHost + Clone + Send + 'static> AudioDevices<H> {
    /// A direct call passes its session, so that statistics report the connection's
    /// latency and bandwidth. Dropped while the devices open, it leaves them to close on
    /// their own.
    pub(crate) async fn start_call_audio(
        &self,
        owner: CallId,
        call_state: &EarlyCallState,
        session: Option<&Arc<SessionState>>,
        end_call: &Arc<Notify>,
        events: FrontendEvents,
    ) -> Result<CallAudio<H>> {
        let audio_session = self.activate_session().await?;

        let statistics_state = StatisticsCollectorState::new(session);
        let loss = Arc::clone(&statistics_state.loss);
        let encoding = if session.is_some() {
            Encoding::Direct(call_state.remote_options())
        } else {
            Encoding::Loopback
        };
        let (stream_error_sender, stream_errors) = unbounded_channel();

        let input = self
            .setup_input(
                owner,
                encoding,
                call_state.capture.header().sample_rate,
                &statistics_state,
                end_call,
                stream_error_sender.clone(),
            )
            .await?;
        let opened = self
            .setup_output(
                call_state.peer,
                call_state.remote_configuration.sample_rate as f64,
                &statistics_state,
                Arc::clone(end_call),
                stream_error_sender,
            )
            .await;
        let output = match opened {
            Ok(output) => output,
            Err(error) => {
                drop(input);
                drop(audio_session);
                self.streams_closed().await;
                return Err(error);
            }
        };

        let stop = CancellationToken::new();
        let reporter = self.controls.statistics_posts.begin();
        let statistics = spawn_task(statistics_collector(
            statistics_state,
            events,
            stop.clone(),
            self.controls.efficiency_mode.load(Relaxed),
            Arc::clone(&self.controls.statistics_paused),
            reporter.clone(),
        ));

        Ok(CallAudio {
            input,
            output,
            stream_errors,
            loss,
            sequence: Arc::clone(&self.controls.audio_sequence),
            remote_sample_rate: call_state.remote_configuration.sample_rate,
            statistics,
            reporter,
            _stop_on_drop: stop.clone().drop_guard(),
            stop,
            network: None,
            session: audio_session,
            devices: self.clone(),
        })
    }
}

impl<H: AudioHost + Clone + Send + 'static> CallAudio<H> {
    /// Starts the workers that carry this call's audio over `connection`.
    pub(crate) fn connect(&mut self, connection: &Connection) {
        self.reporter.connected();
        let input = spawn_task(audio_input(
            self.input.receiver(),
            ConstConnection::new(connection.clone(), Arc::clone(&self.sequence)),
            self.stop.clone(),
        ));
        let output = spawn_task(audio_output(
            self.output.sender(),
            connection.clone(),
            self.stop.clone(),
            Arc::clone(&self.loss),
            self.remote_sample_rate,
        ));
        self.network = Some((input, output));
    }

    pub(crate) fn stream_errors(&mut self) -> &mut UnboundedReceiver<AudioStreamError> {
        &mut self.stream_errors
    }

    /// Plays the input into the output until `end_test` fires or a stream fails.
    pub(crate) async fn loopback(&mut self, end_test: &Arc<Notify>) -> Result<()> {
        loopback(
            self.input.receiver(),
            self.output.sender(),
            &self.stop,
            end_test,
            &mut self.stream_errors,
        )
        .await
    }

    /// Stops the network workers and statistics, waits for them to finish and
    /// then closes the device streams.
    pub(crate) async fn stop(self) -> Result<()> {
        let CallAudio {
            input,
            output,
            statistics,
            stop,
            network,
            session,
            devices,
            ..
        } = self;
        stop.cancel();
        if let Some((input_worker, output_worker)) = network {
            match input_worker.await {
                Ok(Ok(())) => info!(event = "audio_input_joined"),
                Ok(Err(error)) => error!(event = "audio_input_failed", error = %error),
                Err(error) => error!(event = "audio_input_join_failed", error = %error),
            }
            match output_worker.await {
                Ok(Ok(())) => info!(event = "audio_output_joined"),
                Ok(Err(error)) => error!(event = "audio_output_failed", error = %error),
                Err(error) => error!(event = "audio_output_join_failed", error = %error),
            }
        }

        debug!(event = "call_teardown_start");
        // Dropping the helpers closes the device streams. If one still runs, iOS stops it
        // and reports the deactivation as failed.
        drop(input);
        drop(output);
        drop(session);
        devices.streams_closed().await;
        statistics.await?;
        debug!(event = "call_teardown_done");
        Ok(())
    }
}

#[cfg(test)]
mod tests;
