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
        let opened = self
            .setup_output(
                call_state.peer,
                call_state.remote_configuration.sample_rate as f64,
                codec_config.0,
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
mod tests {
    use super::*;
    use crate::internal::call::slot::CallSlot;
    use crate::internal::error::CallEndMessage;
    use crate::internal::media::AudioControls;
    use crate::internal::media::device_thread::Limit;
    use crate::internal::messages::GoodbyeReason;
    use crate::internal::video::call::tests::iroh_pair;
    use crate::overlay::CONNECTED;
    use crate::types::CodecConfig;
    use futures_util::FutureExt;
    use std::pin::{Pin, pin};
    use std::sync::atomic::AtomicBool;
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;
    use telepathy_audio::devices::{
        AudioDeviceList, DeviceError, MockAudioHost, MockAudioInput, MockAudioOutput,
    };
    use telepathy_audio::internal::traits::{AudioInput, AudioOutput};
    use telepathy_audio::io::StreamErrorCallback;
    use telepathy_audio::sea::codec::file::SeaFileHeader;
    use telepathy_audio::sea::decoder::SeaDecoder;
    use telepathy_audio::{CpalError, CpalErrorKind, FRAME_SIZE};
    use tokio::time::timeout;

    const TWELVE_SECONDS: Duration = Duration::from_secs(12);
    /// The limit where the system opens the microphone without asking the user.
    const UNTIL_IT_OPENS: Limit = Limit::Return(TWELVE_SECONDS);
    /// The limit where the system asks the user while the microphone opens.
    const UNTIL_IT_STARTS: Limit = Limit::Start(TWELVE_SECONDS);

    /// A call into the driver that returns when the test lets it.
    #[derive(Clone, Default)]
    struct Gate(Arc<(Mutex<(bool, usize)>, Condvar)>);

    impl Gate {
        fn hold(&self) {
            self.0.0.lock().unwrap().0 = true;
        }

        fn release(&self) {
            self.0.0.lock().unwrap().0 = false;
            self.0.1.notify_all();
        }

        /// The driver's side. Counts the calls that came here.
        fn pass(&self) {
            let (state, changed) = &*self.0;
            let mut state = state.lock().unwrap();
            state.1 += 1;
            while state.0 {
                state = changed.wait(state).unwrap();
            }
        }

        fn entered(&self) -> bool {
            self.0.0.lock().unwrap().1 > 0
        }
    }

    /// Devices that answer when the test lets them, and know which of their streams are
    /// open.
    #[derive(Clone, Default)]
    struct SlowDevices {
        query: Gate,
        microphone: Gate,
        speaker: Gate,
        speaker_is_missing: Arc<AtomicBool>,
        opened: Arc<AtomicUsize>,
        open: Arc<AtomicUsize>,
        /// The thread that closed each stream.
        closed_on: Arc<Mutex<Vec<Option<String>>>>,
        /// The error callbacks of the microphones, the oldest first.
        microphone_errors: Arc<Mutex<Vec<StreamErrorCallback>>>,
    }

    impl SlowDevices {
        fn stream(&self) -> OpenStream {
            self.opened.fetch_add(1, Relaxed);
            self.open.fetch_add(1, Relaxed);
            OpenStream(self.clone())
        }

        /// Waits, off the clock of the test, until `opened` streams were opened and all
        /// but `open` are closed again.
        fn settles_at(&self, opened: usize, open: usize) {
            let patience = std::time::Instant::now() + Duration::from_secs(5);
            let counts = || (self.opened.load(Relaxed), self.open.load(Relaxed));
            while counts() != (opened, open) {
                assert!(
                    std::time::Instant::now() < patience,
                    "streams: {:?}",
                    counts()
                );
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    impl AudioHost for SlowDevices {
        type InputStream = OpenStream;
        type OutputStream = OpenStream;

        fn list_all_devices(&self) -> std::result::Result<AudioDeviceList, DeviceError> {
            Err(DeviceError::NoOutputDevice)
        }

        fn input_sample_rate(&self, _: Option<&str>) -> std::result::Result<u32, DeviceError> {
            self.query.pass();
            Ok(48_000)
        }

        fn open_input(
            &self,
            _: Option<&str>,
            on_error: Option<StreamErrorCallback>,
        ) -> std::result::Result<(impl AudioInput + Send + 'static, u32, OpenStream), DeviceError>
        {
            self.microphone.pass();
            self.microphone_errors.lock().unwrap().extend(on_error);
            Ok((MockAudioInput::default(), 48_000, self.stream()))
        }

        fn open_output(
            &self,
            _: Option<&str>,
            _: Option<StreamErrorCallback>,
        ) -> std::result::Result<(impl AudioOutput + Send + 'static, u32, OpenStream), DeviceError>
        {
            self.speaker.pass();
            if self.speaker_is_missing.load(Relaxed) {
                return Err(DeviceError::NoOutputDevice);
            }
            Ok((MockAudioOutput, 48_000, self.stream()))
        }
    }

    struct OpenStream(SlowDevices);

    impl Drop for OpenStream {
        fn drop(&mut self) {
            let thread = std::thread::current().name().map(str::to_string);
            self.0.closed_on.lock().unwrap().push(thread);
            self.0.open.fetch_sub(1, Relaxed);
        }
    }

    /// A call that is about to open its devices.
    struct Opening {
        host: SlowDevices,
        devices: AudioDevices<SlowDevices>,
        call_state: EarlyCallState,
        end_call: Arc<Notify>,
    }

    impl Opening {
        async fn new() -> Self {
            let host = SlowDevices::default();
            let controls = Arc::new(AudioControls::new(&CodecConfig::new(false, false, 5.0)));
            let devices = AudioDevices::new(host.clone(), controls, &CallSlot::default());
            let capture = devices.plan_call_capture(None).await.unwrap();
            let peer = iroh::SecretKey::generate().public();
            let mut call_state = EarlyCallState::new(peer, Arc::clone(&capture));
            call_state.remote_configuration = capture.header().clone();
            Self {
                host,
                devices,
                call_state,
                end_call: Arc::default(),
            }
        }

        async fn start(&self) -> Result<CallAudio<SlowDevices>> {
            let events = FrontendEvents::new(Arc::new(|_| Box::pin(async { Ok(()) })));
            self.devices
                .start_call_audio(CallId(1), &self.call_state, None, &self.end_call, events)
                .await
        }

        /// Polls `starting` until the driver has the call that `gate` holds up.
        async fn reaches<T>(&self, starting: &mut Pin<&mut impl Future<Output = T>>, gate: &Gate) {
            while !gate.entered() {
                assert!(futures_util::poll!(starting.as_mut()).is_pending());
                tokio::task::yield_now().await;
            }
        }
    }

    fn on_the_device_thread(streams: usize) -> Vec<Option<String>> {
        vec![Some("audio-devices".to_string()); streams]
    }

    /// Times the setup from the moment the driver has the call, with the clock stopped.
    async fn a_device_that_does_not_open_ends_the_setup(
        gate: impl Fn(&SlowDevices) -> &Gate,
    ) -> (Opening, Error) {
        let mut opening = Opening::new().await;
        opening.devices.microphone_open_limit = UNTIL_IT_OPENS;
        gate(&opening.host).hold();
        let error = {
            let mut starting = pin!(opening.start());
            opening.reaches(&mut starting, gate(&opening.host)).await;
            tokio::time::pause();
            let waited = timeout(Duration::from_secs(11), &mut starting).await;
            assert!(waited.is_err(), "the setup gave up early");
            let ended = timeout(Duration::from_secs(1), starting).await;
            ended.expect("the setup waits for the driver").err()
        };
        (opening, error.expect("the device opened"))
    }

    /// The driver still hangs in the open of a call that is over. The next call waits
    /// behind it for as long as it would for its own device, and after that it is refused
    /// at once.
    async fn the_next_call_behind_a_device_that_hangs(
        gate: impl Fn(&SlowDevices) -> &Gate,
    ) -> (Opening, Error) {
        let opening = Opening::new().await;
        gate(&opening.host).hold();
        {
            let mut starting = pin!(opening.start());
            opening.reaches(&mut starting, gate(&opening.host)).await;
            tokio::time::pause();
        }

        tokio::time::advance(Duration::from_secs(11)).await;
        assert!(opening.start().now_or_never().is_none());
        tokio::time::advance(Duration::from_secs(1)).await;
        let refused = opening.start().now_or_never().expect("the call waits");

        let error = refused.err().expect("the device opened");
        (opening, error)
    }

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

    #[tokio::test]
    async fn a_microphone_that_does_not_open_ends_the_setup_after_twelve_seconds() {
        let (opening, error) =
            a_device_that_does_not_open_ends_the_setup(|host| &host.microphone).await;

        let message = CallEndMessage::from_error(&error).into_string();
        assert_eq!(message, "The microphone did not respond");
        assert_eq!(error.to_string(), message);
        assert_eq!(GoodbyeReason::from(&error), GoodbyeReason::AudioDeviceError);
        assert_eq!(opening.host.opened.load(Relaxed), 0);
        opening.host.microphone.release();
        opening.host.settles_at(1, 0);
    }

    #[tokio::test]
    async fn a_microphone_that_asks_the_user_while_it_opens_is_waited_for() {
        let mut opening = Opening::new().await;
        opening.devices.microphone_open_limit = UNTIL_IT_STARTS;
        opening.host.microphone.hold();
        let mut starting = pin!(opening.start());
        opening
            .reaches(&mut starting, &opening.host.microphone)
            .await;
        tokio::time::pause();

        let waited = timeout(Duration::from_secs(600), &mut starting).await;
        assert!(waited.is_err(), "the setup gave up");
        tokio::time::resume();
        opening.host.microphone.release();

        let audio = starting.await.expect("the microphone opens");
        assert_eq!(opening.host.open.load(Relaxed), 2);
        audio.stop().await.unwrap();
    }

    #[tokio::test]
    async fn a_speaker_that_does_not_open_ends_the_setup_after_twelve_seconds() {
        let (opening, error) =
            a_device_that_does_not_open_ends_the_setup(|host| &host.speaker).await;

        let message = CallEndMessage::from_error(&error).into_string();
        assert_eq!(message, "The speaker did not respond");
        assert_eq!(error.to_string(), message);
        assert_eq!(GoodbyeReason::from(&error), GoodbyeReason::AudioDeviceError);
        opening.host.speaker.release();
        opening.host.settles_at(2, 0);
        assert_eq!(
            *opening.host.closed_on.lock().unwrap(),
            on_the_device_thread(2)
        );
    }

    /// Asking for the rate shows the user nothing, so it has the limit also where the open
    /// has none. The clock stops once the driver has the query.
    #[tokio::test]
    async fn a_microphone_that_does_not_tell_its_rate_ends_the_plan_after_twelve_seconds() {
        let host = SlowDevices::default();
        let controls = Arc::new(AudioControls::new(&CodecConfig::new(false, false, 5.0)));
        let mut devices = AudioDevices::new(host.clone(), controls, &CallSlot::default());
        devices.microphone_open_limit = UNTIL_IT_STARTS;
        host.query.hold();
        let mut planning = pin!(devices.plan_call_capture(None));
        while !host.query.entered() {
            assert!(futures_util::poll!(planning.as_mut()).is_pending());
            tokio::task::yield_now().await;
        }
        tokio::time::pause();

        let waited = timeout(Duration::from_secs(11), &mut planning).await;
        assert!(waited.is_err(), "the plan gave up early");
        let ended = timeout(Duration::from_secs(1), planning).await;
        let planned = ended.expect("the plan waits for the microphone");
        let error = planned.err().expect("the microphone told its rate");

        assert_eq!(error.to_string(), "The microphone did not respond");
        host.query.release();
    }

    #[tokio::test]
    async fn a_setup_that_fails_at_the_speaker_has_closed_its_microphone() {
        let opening = Opening::new().await;
        opening.host.speaker_is_missing.store(true, Relaxed);

        let error = opening.start().await.err().expect("the speaker opened");

        assert_eq!(opening.host.open.load(Relaxed), 0, "the microphone is open");
        assert_eq!(opening.host.opened.load(Relaxed), 1);
        let message = CallEndMessage::from_error(&error).into_string();
        assert_eq!(message, "Audio device error");
    }

    /// The call ended while its microphone opened. What opens afterwards is closed on the
    /// device thread, and what it still reports reaches nobody.
    #[tokio::test]
    async fn a_microphone_that_opens_after_its_call_has_ended_is_closed_at_once() {
        let opening = Opening::new().await;
        opening.host.microphone.hold();
        {
            let mut starting = pin!(opening.start());
            opening
                .reaches(&mut starting, &opening.host.microphone)
                .await;
        }
        assert_eq!(opening.host.opened.load(Relaxed), 0);

        opening.host.microphone.release();

        opening.host.settles_at(1, 0);
        assert_eq!(
            *opening.host.closed_on.lock().unwrap(),
            on_the_device_thread(1)
        );
        let unplugged = CpalError::with_message(CpalErrorKind::DeviceNotAvailable, "unplugged");
        opening.host.microphone_errors.lock().unwrap()[0](unplugged);
        let ends_a_call = opening.end_call.notified().now_or_never();
        assert!(ends_a_call.is_none(), "the late microphone ended a call");
    }

    #[tokio::test]
    async fn the_next_call_is_told_at_once_that_a_microphone_which_hangs_does_not_respond() {
        let (opening, error) =
            the_next_call_behind_a_device_that_hangs(|host| &host.microphone).await;

        assert_eq!(error.to_string(), "The microphone did not respond");
        opening.host.microphone.release();
        opening.host.settles_at(1, 0);
    }

    #[tokio::test]
    async fn the_next_call_is_told_at_once_that_a_speaker_which_hangs_does_not_respond() {
        let (opening, error) = the_next_call_behind_a_device_that_hangs(|host| &host.speaker).await;

        assert_eq!(error.to_string(), "The speaker did not respond");
        opening.host.speaker.release();
        opening.host.settles_at(2, 0);
    }

    #[tokio::test]
    async fn the_next_call_opens_its_devices_once_the_late_microphone_has_closed() {
        let opening = Opening::new().await;
        opening.host.microphone.hold();
        {
            let mut starting = pin!(opening.start());
            opening
                .reaches(&mut starting, &opening.host.microphone)
                .await;
        }
        let mut next = pin!(opening.start());
        assert!(futures_util::poll!(next.as_mut()).is_pending());

        opening.host.microphone.release();
        let audio = timeout(Duration::from_secs(5), next).await;

        let audio = audio.expect("the next call opens its devices").unwrap();
        assert_eq!(opening.host.opened.load(Relaxed), 3);
        assert_eq!(opening.host.open.load(Relaxed), 2);
        audio.stop().await.unwrap();
        assert_eq!(opening.host.open.load(Relaxed), 0, "stop returned first");
        assert_eq!(
            *opening.host.closed_on.lock().unwrap(),
            on_the_device_thread(3)
        );
    }
}
