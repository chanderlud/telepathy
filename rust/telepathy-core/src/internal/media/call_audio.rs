//! Audio for one direct call or audio test. Opens the device streams, runs the
//! network workers and the statistics collector, and stops and joins them as one.

use crate::internal::Result;
use crate::internal::call::slot::CallId;
use crate::internal::error::{AudioStreamError, Error};
use crate::internal::frontend_events::FrontendEvents;
use crate::internal::media::audio::{
    AudioDevices, AudioSession, InputHelper, OutputHelper, loopback,
};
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
}

impl<H: AudioHost + Clone> AudioDevices<H> {
    /// A direct call passes its session, so that statistics report the connection's
    /// latency and bandwidth.
    pub(crate) async fn start_call_audio(
        &self,
        owner: CallId,
        call_state: &EarlyCallState,
        session: Option<&Arc<SessionState>>,
        end_call: &Arc<Notify>,
        events: FrontendEvents,
    ) -> Result<CallAudio<H>> {
        let audio_session = AudioSession::activate();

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
            _stop_on_drop: stop.clone().drop_guard(),
            stop,
            network: None,
            session: audio_session,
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
        statistics.await?;
        debug!(event = "call_teardown_done");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::call::slot::CallSlot;
    use crate::internal::media::AudioControls;
    use crate::internal::video::call::tests::iroh_pair;
    use crate::overlay::CONNECTED;
    use crate::types::CodecConfig;
    use std::time::Duration;
    use telepathy_audio::FRAME_SIZE;
    use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
    use telepathy_audio::sea::codec::file::SeaFileHeader;
    use telepathy_audio::sea::decoder::SeaDecoder;

    /// The next call reuses the overlay and the sequence number, so nothing of this one may
    /// still run once it has stopped.
    #[tokio::test]
    async fn a_stopped_call_has_no_worker_left() {
        let (_client, _server, connection, peer) = iroh_pair().await;
        let controls = Arc::new(AudioControls::new(&CodecConfig::new(true, true, 5.0)));
        let host = MockAudioHost::<MockAudioInput, MockAudioOutput>::default();
        let devices = AudioDevices::new(host, Arc::clone(&controls), &CallSlot::default());
        let capture = devices.plan_call_capture(None).await.unwrap();
        let mut call_state = EarlyCallState::new(peer.remote_id(), Arc::clone(&capture));
        call_state.remote_configuration = capture.header().clone();
        let mut audio = devices
            .start_call_audio(
                CallId(1),
                &call_state,
                None,
                &Arc::default(),
                FrontendEvents::new(Arc::new(|_| Box::pin(async { Ok(()) }))),
            )
            .await
            .unwrap();
        audio.connect(&connection);
        peer.read_datagram().await.expect("the call sends audio");
        assert!(CONNECTED.load(Relaxed));

        audio.stop().await.unwrap();

        assert!(!CONNECTED.load(Relaxed), "the statistics still run");
        let sequence_holders = Arc::strong_count(&controls.audio_sequence);
        assert_eq!(sequence_holders, 1, "the uplink still runs");
    }

    /// The peer decodes both bitrate modes alike, so only the first byte of a SEA chunk
    /// shows which one the user got.
    #[tokio::test]
    async fn the_peer_hears_the_microphone_in_the_selected_encoding() {
        for (codec, chunk_type) in [
            (CodecConfig::new(false, true, 5.0), None),
            (CodecConfig::new(true, false, 5.0), Some(1)),
            (CodecConfig::new(true, true, 5.0), Some(2)),
        ] {
            let (_client, _server, connection, peer) = iroh_pair().await;
            let host = MockAudioHost::<MockAudioInput, MockAudioOutput>::default();
            let controls = Arc::new(AudioControls::new(&codec));
            let devices = AudioDevices::new(host, controls, &CallSlot::default());
            let capture = devices.plan_call_capture(None).await.unwrap();
            let mut call_state = EarlyCallState::new(peer.remote_id(), Arc::clone(&capture));
            call_state.remote_configuration = capture.header().clone();
            let mut audio = devices
                .start_call_audio(
                    CallId(1),
                    &call_state,
                    None,
                    &Arc::default(),
                    FrontendEvents::new(Arc::new(|_| Box::pin(async { Ok(()) }))),
                )
                .await
                .unwrap();
            audio.connect(&connection);

            let packet = tokio::time::timeout(Duration::from_secs(10), peer.read_datagram())
                .await
                .expect("the call sends audio")
                .unwrap();
            audio.stop().await.unwrap();

            // The sequence number comes first.
            let frame = &packet[4..];
            let samples = if let Some(chunk_type) = chunk_type {
                assert_eq!(frame[0], chunk_type, "{codec:?}");
                let mut decoder = SeaDecoder::new(SeaFileHeader {
                    version: 1,
                    channels: 1,
                    chunk_size: frame.len() as u16,
                    frames_per_chunk: FRAME_SIZE as u16,
                    sample_rate: 48_000,
                })
                .unwrap();
                let mut samples = [0; FRAME_SIZE];
                decoder.decode_frame(frame, &mut samples).unwrap();
                samples.to_vec()
            } else {
                assert_eq!(frame.len(), 2 * FRAME_SIZE);
                let samples = frame.as_chunks::<2>().0.iter();
                samples.map(|sample| i16::from_ne_bytes(*sample)).collect()
            };
            // The test microphone repeats a ramp from -0.25 to 0.25.
            let peak = samples.iter().max().unwrap();
            assert!((7_000..9_500).contains(peak), "{codec:?}: {peak}");
        }
    }
}
