//! Audio for one direct call or audio test. Opens the device streams, runs the
//! network workers and the statistics collector, and stops and joins them as one.

use crate::internal::Result;
use crate::internal::call::slot::CallId;
use crate::internal::error::{AudioStreamError, Error};
use crate::internal::frontend_events::FrontendEvents;
use crate::internal::media::audio::{AudioDevices, InputHelper, OutputHelper, loopback};
#[cfg(target_os = "ios")]
use crate::internal::media::audio::{configure_audio_session, deactivate_audio_session};
use crate::internal::media::connections::{ConstConnection, audio_input, audio_output};
use crate::internal::media::statistics::{StatisticsReporter, statistics_collector};
use crate::internal::media::{EarlyCallState, StatisticsCollectorState};
use crate::internal::runtime::{JoinHandle, spawn_task};
use crate::internal::session::SessionState;
use iroh::endpoint::Connection;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicU32, AtomicUsize};
use telepathy_audio::devices::AudioHost;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info};

type NetworkWorker = JoinHandle<std::result::Result<(), Error>>;

/// The audio resources of one call. Samples and packets move between the
/// device streams and the network workers without passing through the call's
/// controller, which only observes stream errors.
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
    network: Option<(NetworkWorker, NetworkWorker)>,
}

impl<H: AudioHost + Clone> AudioDevices<H> {
    /// Opens the input and output streams for a call and starts its statistics.
    /// `owner` is the call slot the call holds.
    /// A direct call passes its session so statistics report the connection's
    /// latency and bandwidth.
    pub(crate) async fn start_call_audio(
        &self,
        owner: CallId,
        call_state: &EarlyCallState,
        session: Option<&Arc<SessionState>>,
        end_call: &Arc<Notify>,
        events: FrontendEvents,
    ) -> Result<CallAudio<H>> {
        // on ios the audio session must be configured
        #[cfg(target_os = "ios")]
        configure_audio_session();

        let statistics_state = StatisticsCollectorState::new(session);
        let loss = Arc::clone(&statistics_state.loss);
        // the two clients agree on these codec options
        let codec_config = call_state.codec_config();
        let (stream_error_sender, stream_errors) = unbounded_channel();

        let input = self
            .setup_input(
                owner,
                &call_state.capture,
                codec_config,
                &statistics_state,
                end_call,
                stream_error_sender.clone(),
            )
            .await?;
        let output = self
            .setup_output(
                call_state.peer,
                call_state.remote_configuration.sample_rate as f64,
                codec_config.0,
                &statistics_state,
                Arc::clone(end_call),
                stream_error_sender,
            )
            .await?;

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
            stop,
            network: None,
        })
    }
}

impl<H: AudioHost> CallAudio<H> {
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

    /// Errors reported by the device streams while the call runs.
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
            input: _input,
            output: _output,
            statistics,
            stop,
            network,
            ..
        } = self;
        stop.cancel();
        if let Some((input, output)) = network {
            match input.await {
                Ok(Ok(())) => info!(event = "audio_input_joined"),
                Ok(Err(error)) => error!(event = "audio_input_failed", error = %error),
                Err(error) => error!(event = "audio_input_join_failed", error = %error),
            }
            match output.await {
                Ok(Ok(())) => info!(event = "audio_output_joined"),
                Ok(Err(error)) => error!(event = "audio_output_failed", error = %error),
                Err(error) => error!(event = "audio_output_join_failed", error = %error),
            }
        }

        debug!(event = "call_teardown_start");
        // on ios the audio session must be deactivated
        #[cfg(target_os = "ios")]
        deactivate_audio_session();
        statistics.await?;
        // dropping the input and output helpers closes the device streams
        debug!(event = "call_teardown_done");
        Ok(())
    }
}
