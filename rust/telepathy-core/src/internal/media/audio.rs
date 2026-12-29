use crate::internal::call::slot::{CallId, CallSlot};
use crate::internal::error::{AudioStreamDirection, AudioStreamError, ErrorKind};
use crate::internal::media::device_thread::{DeviceStream, DeviceThread, Failure, Limit};
use crate::internal::media::{AudioControls, CapturePlan, CodecOptions, StatisticsCollectorState};
use crate::internal::messages::AudioHeader;
use crate::internal::{HELLO_TIMEOUT, OFFER_ANSWER_MARGIN, Result};
use bytes::Bytes;
use iroh::PublicKey;
use kanal::AsyncReceiver;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;
#[cfg(target_family = "wasm")]
use telepathy_audio::WebAudioWrapper;
use telepathy_audio::devices::AudioHost;
use telepathy_audio::error::is_stream_diagnostic;
use telepathy_audio::io::{
    AudioDataSink, AudioDataSource, AudioInputBuilder, AudioInputHandle, AudioOutputBuilder,
    AudioOutputHandle, CodecBitrateMode, ProcessorEnd, traits::ClosedOrFailed,
};
use telepathy_audio::{CpalError, FRAME_SIZE};
use tokio::select;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, error::TryRecvError};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, warn};

/// The codec options of every room stream, whatever the user selected for
/// direct calls.
const ROOM_CODEC: CodecOptions = (true, true, 5_f32);

/// The rate noise suppression works at. It also stands in for a microphone rate
/// that peers refuse.
const STANDARD_SAMPLE_RATE: u32 = 48_000;

/// How long a device may take to answer. A caller waits this long for its answer, and a
/// setup that waits for the device still ends as an unanswered offer before it.
const DEVICE_LIMIT: Duration = HELLO_TIMEOUT.saturating_add(OFFER_ANSWER_MARGIN);

const ANSWER_LIMIT: Limit = Limit::Return(DEVICE_LIMIT);

/// A change of the audio session counts as the microphone's, which a call opens next.
const SESSION_DEVICE: AudioStreamDirection = AudioStreamDirection::Input;

/// macOS holds the call that opens the microphone for as long as it asks the user for it,
/// so there the limit ends when that call starts.
const MICROPHONE_OPEN_LIMIT: Limit = if cfg!(target_os = "macos") {
    Limit::Start(DEVICE_LIMIT)
} else {
    ANSWER_LIMIT
};

/// Device access for a call or room. Workers share live controls without
/// retaining the runtime or session directory.
#[derive(Clone)]
pub(crate) struct AudioDevices<H> {
    host: H,
    pub(crate) controls: Arc<AudioControls>,
    /// Opens and closes the streams, so that no call waits in the driver itself.
    thread: DeviceThread,
    pub(super) microphone_open_limit: Limit,
    /// Holds the web build's microphone until the owning call's audio starts.
    #[cfg(target_family = "wasm")]
    call_slot: CallSlot,
}

impl<H: AudioHost + Clone + Send + 'static> AudioDevices<H> {
    #[cfg_attr(not(target_family = "wasm"), expect(unused_variables))]
    pub(crate) fn new(host: H, controls: Arc<AudioControls>, call_slot: &CallSlot) -> Self {
        Self {
            host,
            controls,
            thread: DeviceThread::default(),
            microphone_open_limit: MICROPHONE_OPEN_LIMIT,
            #[cfg(target_family = "wasm")]
            call_slot: call_slot.clone(),
        }
    }

    pub(crate) fn list(&self) -> Result<telepathy_audio::devices::AudioDeviceList> {
        Ok(self.host.list_all_devices()?)
    }

    /// Activates the audio session for the streams of a call or room. Take it before they
    /// open, so a failed setup gives it back.
    pub(crate) async fn activate_session(&self) -> Result<AudioSession> {
        let thread = self.thread.clone();
        let activating = self.thread.run(SESSION_DEVICE, ANSWER_LIMIT, move || {
            #[cfg(target_os = "ios")]
            configure_audio_session();
            AudioSession { thread }
        });
        activating.await.map_err(device_failure)
    }

    /// Resolves when the streams and sessions that were dropped so far are closed. It
    /// gives up after three seconds, and does not wait behind a driver call that nobody
    /// waits for any more.
    pub(crate) async fn streams_closed(&self) {
        self.thread.closed().await;
    }

    /// Opens the microphone on the device thread. When the caller stops waiting, a
    /// microphone that opens later is closed there, and what it reports reaches nobody.
    #[cfg_attr(not(target_family = "wasm"), expect(unused_variables))]
    pub(crate) async fn setup_input(
        &self,
        owner: CallId,
        plan: &CapturePlan,
        codec_options: CodecOptions,
        statistics_state: &StatisticsCollectorState,
        end_call: &Arc<Notify>,
        stream_error: UnboundedSender<AudioStreamError>,
    ) -> Result<InputHelper<H::InputStream>> {
        let audio = &self.controls;
        let (codec_enabled, vbr, residual_bits) = codec_options;
        let (sender, receiver) = kanal::bounded_async(live_queue_frames(plan.header.sample_rate));
        let reporter = StreamReporter::new(
            AudioStreamDirection::Input,
            stream_error,
            Arc::clone(end_call),
        );
        let exit_reporter = reporter.clone();
        let retirement = reporter.retirement();

        let mut builder = AudioInputBuilder::new()
            .device(plan.input_device.clone())
            // The device can open at another rate than it reported, when the
            // system default changed since. The peer plays the announced rate.
            .output_sample_rate(plan.header.sample_rate)
            .input_volume_shared(audio.get_input_volume())
            .rms_threshold_shared(audio.get_rms_threshold())
            .muted_shared(&audio.muted)
            .rms_shared(&statistics_state.input_rms)
            .on_error(move |error| reporter.device_error(&error))
            .on_exit(move |exit| exit_reporter.processor_exit(exit))
            .sink(KanalSink::new(sender));

        if codec_enabled {
            builder = builder
                .codec(
                    if vbr {
                        CodecBitrateMode::Vbr
                    } else {
                        CodecBitrateMode::Cbr
                    },
                    residual_bits,
                )
                // encoder-only, so the local preference applies even when the
                // peer is the one that asked for VBR
                .codec_vbr_effort(plan.codec_vbr_effort);
        }

        if let Some(model) = &plan.denoise {
            builder = builder.denoise(model.clone());
        }

        #[cfg(target_family = "wasm")]
        {
            // `plan_capture` has opened the input. If it is missing, end the call with an
            // error, because a panic would take down the app.
            let wrapper = self
                .call_slot
                .take_web_input(owner)
                .ok_or_else(web_input_missing)?;

            builder = builder.web_audio_wrapper(wrapper);
        }

        let (host, thread) = (self.host.clone(), self.thread.clone());
        let device = AudioStreamDirection::Input;
        let opening = self
            .thread
            .run(device, self.microphone_open_limit, move || {
                let handle = builder.build(&host)?;
                Ok::<_, telepathy_audio::Error>(DeviceStream::new(handle, device, thread))
            });
        let stream = opening.await.map_err(device_failure)??;
        Ok(InputHelper::new(retirement, stream, receiver))
    }

    /// Like [`Self::setup_input`], for the speaker.
    pub(crate) async fn setup_output(
        &self,
        peer: PublicKey,
        remote_sample_rate: f64,
        codec_enabled: bool,
        statistics_state: &StatisticsCollectorState,
        end_call: Arc<Notify>,
        stream_error: UnboundedSender<AudioStreamError>,
    ) -> Result<OutputHelper<H::OutputStream>> {
        let audio = &self.controls;
        let device_id = audio.output_device.lock().await.clone();
        let (sender, receiver) = kanal::bounded(live_queue_frames(remote_sample_rate as u32));
        let output_volume = audio.output_volume_for_peer(peer)?;
        let reporter = StreamReporter::new(AudioStreamDirection::Output, stream_error, end_call);
        let exit_reporter = reporter.clone();
        let retirement = reporter.retirement();
        let builder = AudioOutputBuilder::new()
            .source(KanalSource::new(receiver))
            .device(device_id)
            .sample_rate(remote_sample_rate as u32)
            .output_volume_shared(&output_volume)
            .deafened_shared(&audio.deafened)
            .rms_shared(&statistics_state.output_rms)
            .loss_shared(&statistics_state.loss)
            .codec(codec_enabled)
            .on_error(move |error| reporter.device_error(&error))
            .on_exit(move |exit| exit_reporter.processor_exit(exit));

        let (host, thread) = (self.host.clone(), self.thread.clone());
        let device = AudioStreamDirection::Output;
        let opening = self.thread.run(device, ANSWER_LIMIT, move || {
            let handle = builder.build(&host)?;
            Ok::<_, telepathy_audio::Error>(DeviceStream::new(handle, device, thread))
        });
        let stream = opening.await.map_err(device_failure)??;
        Ok(OutputHelper::new(retirement, stream, sender))
    }

    /// Reads the microphone settings for a direct call or audio test.
    /// `owner` is the call slot the setup is for, if the caller knows it.
    pub(crate) async fn plan_call_capture(
        &self,
        owner: Option<CallId>,
    ) -> Result<Arc<CapturePlan>> {
        let codec = self.controls.codec_config();
        let codec_options = (codec.enabled, codec.vbr, codec.residual_bits);
        self.plan_capture(owner, codec_options, codec.vbr_effort)
            .await
    }

    /// Reads the microphone settings for a room. Every member's leg announces
    /// this plan, because the room opens one input for all of them.
    pub(crate) async fn plan_room_capture(&self, owner: CallId) -> Result<Arc<CapturePlan>> {
        let vbr_effort = self.controls.codec_config().vbr_effort;
        self.plan_capture(Some(owner), ROOM_CODEC, vbr_effort).await
    }

    #[cfg_attr(not(target_family = "wasm"), expect(unused_variables))]
    async fn plan_capture(
        &self,
        owner: Option<CallId>,
        (codec_enabled, vbr, residual_bits): CodecOptions,
        vbr_effort: u8,
    ) -> Result<Arc<CapturePlan>> {
        // The web build opens the microphone here, except for an outgoing start, which
        // has installed it already.
        #[cfg(target_family = "wasm")]
        let input_sample_rate = self.ensure_web_input(owner).await?;

        let audio = &self.controls;
        let denoise = if audio.denoise.load(Relaxed) {
            Some(audio.denoise_model.read().await.clone())
        } else {
            None
        };
        // Held through the query, so the setups of a replaced session and of its
        // replacement ask the device one after the other.
        let input_device = audio.input_device.lock().await;
        let sample_rate = if denoise.is_some() {
            STANDARD_SAMPLE_RATE
        } else {
            #[cfg(target_family = "wasm")]
            let device_rate = input_sample_rate;
            #[cfg(not(target_family = "wasm"))]
            let device_rate = {
                let (host, device) = (self.host.clone(), input_device.clone());
                let asking =
                    self.thread
                        .run(AudioStreamDirection::Input, ANSWER_LIMIT, move || {
                            host.input_sample_rate(device.as_deref())
                        });
                asking.await.map_err(device_failure)??
            };
            if AudioHeader::accepts_sample_rate(device_rate) {
                device_rate
            } else {
                STANDARD_SAMPLE_RATE
            }
        };

        Ok(Arc::new(CapturePlan::new(
            input_device.clone(),
            denoise,
            vbr_effort,
            AudioHeader {
                sample_rate,
                codec_enabled,
                vbr,
                residual_bits: residual_bits as f64,
            },
        )))
    }

    /// Opens the microphone for `owner` unless the call slot already holds one, and
    /// returns its sample rate. An owner that lost the slot meanwhile gets no error,
    /// because its negotiation checks that itself.
    #[cfg(target_family = "wasm")]
    async fn ensure_web_input(&self, owner: Option<CallId>) -> Result<u32> {
        if let Some(sample_rate) = self.call_slot.web_input_sample_rate() {
            return Ok(sample_rate);
        }
        let wrapper = open_web_input().await?;
        let sample_rate = wrapper.sample_rate();
        if let Some(owner) = owner {
            self.call_slot.install_web_input(owner, wrapper);
        }
        Ok(sample_rate)
    }

    /// Opens the input a public start needs before its directory turn, which
    /// installs it (see [`StagedCallInput`]).
    pub(crate) async fn stage_call_input(&self) -> Result<StagedCallInput> {
        cfg_if::cfg_if! {
            if #[cfg(target_family = "wasm")] {
                let wrapper = open_web_input().await?;
                Ok(StagedCallInput {
                    staged: Arc::new(std::sync::Mutex::new(Some(wrapper))),
                })
            } else {
                Ok(StagedCallInput::default())
            }
        }
    }
}

/// Audio input a public start opened before its directory turn. The turn installs it
/// before it notifies the session, so the session never sets up a call without it. Native
/// builds stage nothing.
#[derive(Clone, Default)]
pub(crate) struct StagedCallInput {
    #[cfg(target_family = "wasm")]
    staged: Arc<std::sync::Mutex<Option<WebAudioWrapper>>>,
}

impl StagedCallInput {
    /// Moves the staged input into the call slot `owner` just acquired. Runs
    /// inside a directory turn, so it never waits.
    #[cfg_attr(not(target_family = "wasm"), expect(unused_variables))]
    pub(crate) fn install(&self, call_slot: &CallSlot, owner: CallId) {
        #[cfg(target_family = "wasm")]
        {
            let staged = self
                .staged
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(input) = staged {
                call_slot.install_web_input(owner, input);
            }
        }
    }
}

/// Reports the failure of one stream, in its device or in its processor thread,
/// to the call or room that opened it.
#[derive(Clone)]
struct StreamReporter {
    direction: AudioStreamDirection,
    retired: Arc<AtomicBool>,
    errors: UnboundedSender<AudioStreamError>,
    end_call: Arc<Notify>,
}

impl StreamReporter {
    fn new(
        direction: AudioStreamDirection,
        errors: UnboundedSender<AudioStreamError>,
        end_call: Arc<Notify>,
    ) -> Self {
        Self {
            direction,
            retired: Arc::default(),
            errors,
            end_call,
        }
    }

    /// Marks the stream as no longer in use once it drops.
    fn retirement(&self) -> StreamRetirement {
        StreamRetirement(Arc::clone(&self.retired))
    }

    fn device_error(&self, error: &CpalError) {
        if is_stream_diagnostic(error) {
            warn!(direction = ?self.direction, %error, "audio_stream_diagnostic");
            return;
        }
        self.report(error.to_string());
    }

    fn processor_exit(&self, exit: std::result::Result<ProcessorEnd, telepathy_audio::Error>) {
        match exit {
            // The network side let go of the stream, because its peer left or
            // its call ended.
            Ok(ProcessorEnd::ChannelClosed) => {}
            Ok(ProcessorEnd::DeviceEnded) => self.report("the device stopped".to_string()),
            Err(error) => self.report(error.to_string()),
        }
    }

    fn report(&self, message: String) {
        if self.retired.load(Relaxed) {
            debug!(direction = ?self.direction, message, "retired_audio_stream_ended");
            return;
        }
        error!(direction = ?self.direction, message, "audio_stream_failed");
        let error = AudioStreamError::new(self.direction, message, Arc::clone(&self.retired));
        if self.errors.send(error).is_err() {
            self.end_call.notify_one();
        }
    }
}

struct StreamRetirement(Arc<AtomicBool>);

impl Drop for StreamRetirement {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

pub(crate) struct OutputHelper<O: Send + 'static> {
    /// Declared first, so the stream is retired before its device closes.
    _retirement: StreamRetirement,
    _stream: DeviceStream<AudioOutputHandle<O>>,
    sender: Option<kanal::Sender<Bytes>>,
}

impl<O: Send + 'static> OutputHelper<O> {
    fn new(
        retirement: StreamRetirement,
        stream: DeviceStream<AudioOutputHandle<O>>,
        sender: kanal::Sender<Bytes>,
    ) -> Self {
        Self {
            _retirement: retirement,
            _stream: stream,
            sender: Some(sender),
        }
    }

    pub(crate) fn sender(&mut self) -> kanal::Sender<Bytes> {
        self.sender.take().expect("sender already taken")
    }
}

pub(crate) struct InputHelper<I: Send + 'static> {
    /// Declared first, so the stream is retired before its device closes.
    _retirement: StreamRetirement,
    _stream: DeviceStream<AudioInputHandle<I>>,
    receiver: Option<kanal::AsyncReceiver<Bytes>>,
}

impl<I: Send + 'static> InputHelper<I> {
    fn new(
        retirement: StreamRetirement,
        stream: DeviceStream<AudioInputHandle<I>>,
        receiver: kanal::AsyncReceiver<Bytes>,
    ) -> Self {
        Self {
            _retirement: retirement,
            _stream: stream,
            receiver: Some(receiver),
        }
    }

    pub(crate) fn receiver(&mut self) -> kanal::AsyncReceiver<Bytes> {
        self.receiver.take().expect("receiver already taken")
    }
}

struct KanalSink {
    sender: kanal::Sender<Bytes>,
}

impl KanalSink {
    fn new(sender: kanal::AsyncSender<Bytes>) -> Self {
        Self {
            sender: sender.to_sync(),
        }
    }
}

impl AudioDataSink for KanalSink {
    fn send(&self, data: Bytes) -> std::result::Result<(), ClosedOrFailed> {
        // The frame is dropped when the queue is full. Waiting would stall the device.
        self.sender
            .try_send(data)
            .map(|_queued| ())
            .map_err(|_| ClosedOrFailed::Closed)
    }
}

struct KanalSource {
    receiver: kanal::Receiver<Bytes>,
}

impl KanalSource {
    fn new(receiver: kanal::Receiver<Bytes>) -> Self {
        Self { receiver }
    }
}

impl AudioDataSource for KanalSource {
    fn recv(&self) -> std::result::Result<Bytes, ClosedOrFailed> {
        self.receiver.recv().map_err(|_| ClosedOrFailed::Closed)
    }
}

/// The device's audio session, which is active until this is dropped. Only iOS has one.
/// It changes on the device thread, behind the streams that still open or close there.
pub(crate) struct AudioSession {
    thread: DeviceThread,
}

impl Drop for AudioSession {
    fn drop(&mut self) {
        self.thread.post(SESSION_DEVICE, || {
            #[cfg(target_os = "ios")]
            deactivate_audio_session();
        });
    }
}

/// The error of a call whose device thread gave it no result.
fn device_failure(failure: Failure) -> crate::internal::error::Error {
    error!(?failure, "audio_device_call_failed");
    match failure {
        Failure::Unresponsive(AudioStreamDirection::Input) => {
            ErrorKind::MicrophoneUnresponsive.into()
        }
        Failure::Unresponsive(AudioStreamDirection::Output) => {
            ErrorKind::SpeakerUnresponsive.into()
        }
        Failure::NoThread => ErrorKind::AudioThreadNotStarted.into(),
    }
}

/// The error a call gets when the web build has no microphone input to use.
#[cfg(target_family = "wasm")]
fn web_input_missing() -> crate::internal::error::Error {
    crate::internal::error::ErrorKind::AudioInputStream("no microphone input is open".to_string())
        .into()
}

/// Opens the microphone, which waits for as long as the browser's prompt stays open. If
/// the caller stops waiting, a microphone that opens later closes at once. The browser
/// calls are not `Send` but the session's task is, so they run on a local task.
#[cfg(target_family = "wasm")]
async fn open_web_input() -> Result<WebAudioWrapper> {
    let (opened, receiver) = tokio::sync::oneshot::channel();
    crate::internal::runtime::spawn_local_task(async move {
        let _ = opened.send(WebAudioWrapper::new().await);
    });
    Ok(receiver.await.map_err(|_| web_input_missing())??)
}

/// How many frames can wait between an audio processor and the network: a second of audio.
/// Older audio is not worth playing, so new frames are dropped until the reader catches up.
fn live_queue_frames(sample_rate: u32) -> usize {
    (sample_rate as usize / FRAME_SIZE).max(1)
}

/// Used for audio tests, plays the input into the output
pub(crate) async fn loopback(
    input_receiver: AsyncReceiver<Bytes>,
    output_sender: kanal::Sender<Bytes>,
    cancel: &CancellationToken,
    end_call: &Arc<Notify>,
    stream_errors: &mut UnboundedReceiver<AudioStreamError>,
) -> Result<()> {
    let mut stream_errors_open = true;

    loop {
        select! {
            biased;

            error = stream_errors.recv(), if stream_errors_open => {
                if let Some(error) = error {
                    return Err(error.into_error_kind().into());
                }
                stream_errors_open = false;
            }
            _ = end_call.notified() => {
                break;
            }
            _ = cancel.cancelled() => {
                break;
            },
            message = input_receiver.recv() => {
                if let Ok(message) = message {
                    if output_sender.try_send(message).is_err() {
                        break;
                    }
                } else {
                    break;
                }
            },
        }
    }

    match stream_errors.try_recv() {
        Ok(error) => Err(error.into_error_kind().into()),
        Err(TryRecvError::Empty | TryRecvError::Disconnected) => Ok(()),
    }
}

#[cfg(target_os = "ios")]
fn configure_audio_session() {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    use objc2_foundation::ns_string;

    /// `AVAudioSessionCategoryOptionAllowBluetoothHFP`, without which a Bluetooth
    /// headset cannot carry the call.
    const ALLOW_BLUETOOTH_HFP: u64 = 0x4;
    /// `AVAudioSessionCategoryOptionDefaultToSpeaker`, which plays through the speaker
    /// where iOS would use the earpiece.
    const DEFAULT_TO_SPEAKER: u64 = 0x8;

    let _session_change = telepathy_audio::devices::lock_session_change();
    unsafe {
        let av_audio_session: *mut AnyObject = msg_send![class!(AVAudioSession), sharedInstance];

        let category = ns_string!("AVAudioSessionCategoryPlayAndRecord");
        let mode = ns_string!("AVAudioSessionModeDefault");
        let mut error: *mut AnyObject = std::ptr::null_mut();

        let success: Bool = msg_send![av_audio_session, setCategory: category,
            mode: mode,
            options: ALLOW_BLUETOOTH_HFP | DEFAULT_TO_SPEAKER,
            error: &mut error];

        if success == Bool::NO {
            tracing::error!("Failed to set AVAudioSession category.");
        }

        let success: Bool = msg_send![av_audio_session, setActive: Bool::YES, error: &mut error];

        if success == Bool::NO {
            tracing::error!("Failed to activate AVAudioSession.");
        }
    }
}

#[cfg(target_os = "ios")]
fn deactivate_audio_session() {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};

    let _session_change = telepathy_audio::devices::lock_session_change();
    unsafe {
        let av_audio_session: *mut AnyObject = msg_send![class!(AVAudioSession), sharedInstance];

        let mut error: *mut AnyObject = std::ptr::null_mut();
        let success: Bool = msg_send![av_audio_session, setActive: Bool::NO, error: &mut error];

        if success == Bool::NO {
            tracing::error!("Failed to deactivate AVAudioSession.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use telepathy_audio::devices::{MockAudioHost, MockAudioInput};
    use telepathy_audio::internal::traits::AudioOutput;
    use tokio::sync::mpsc::unbounded_channel;

    type Ending = fn(&mut TestedDevices);

    /// A speaker whose write blocks until the test ends it.
    #[derive(Clone)]
    struct BlockedSpeaker {
        release: kanal::Receiver<()>,
        entered: Arc<AtomicBool>,
    }

    impl AudioOutput for BlockedSpeaker {
        fn is_full(&self) -> bool {
            false
        }

        fn write_samples(
            &mut self,
            samples: &[f32],
        ) -> std::result::Result<usize, telepathy_audio::Error> {
            self.entered.store(true, Relaxed);
            let _ = self.release.recv();
            Ok(samples.len())
        }
    }

    /// A microphone whose device is gone.
    #[derive(Clone)]
    struct EndedMicrophone;

    impl telepathy_audio::internal::traits::AudioInput for EndedMicrophone {
        fn read_into(
            &mut self,
            _: &mut [f32],
        ) -> std::result::Result<usize, telepathy_audio::Error> {
            Ok(0)
        }
    }

    /// Audio that reports a failure of the speaker when it is dropped.
    struct ReportsWhenDropped(UnboundedSender<AudioStreamError>);

    impl AsRef<[u8]> for ReportsWhenDropped {
        fn as_ref(&self) -> &[u8] {
            &[7; 960]
        }
    }

    impl Drop for ReportsWhenDropped {
        fn drop(&mut self) {
            self.0.send(speaker_failure()).unwrap();
        }
    }

    /// The devices' ends of the channels of an audio test.
    struct TestedDevices {
        microphone: Option<kanal::AsyncSender<Bytes>>,
        speaker: Option<kanal::Receiver<Bytes>>,
        errors: Option<UnboundedSender<AudioStreamError>>,
        cancel: CancellationToken,
        end_test: Arc<Notify>,
    }

    impl TestedDevices {
        fn capture(&self, frame: Bytes) {
            let microphone = self.microphone.as_ref().unwrap();
            assert!(microphone.try_send(frame).unwrap());
        }

        fn report_failure(&self) {
            let errors = self.errors.as_ref().unwrap();
            errors.send(speaker_failure()).unwrap();
        }
    }

    fn speaker_failure() -> AudioStreamError {
        AudioStreamError::new(
            AudioStreamDirection::Output,
            "headphones unplugged".to_string(),
            Arc::default(),
        )
    }

    /// Plays one frame in an audio test, lets a device or the user end it and returns its
    /// result.
    async fn audio_test_ended_by(end: impl FnOnce(&mut TestedDevices)) -> Result<()> {
        let (microphone, input) = kanal::bounded_async(4);
        let (output, speaker) = kanal::bounded(4);
        let (errors, mut stream_errors) = unbounded_channel();
        let cancel = CancellationToken::new();
        let end_test = Arc::new(Notify::new());
        let mut devices = TestedDevices {
            microphone: Some(microphone),
            speaker: Some(speaker),
            errors: Some(errors),
            cancel: cancel.clone(),
            end_test: Arc::clone(&end_test),
        };
        let mut test = std::pin::pin!(loopback(
            input,
            output,
            &cancel,
            &end_test,
            &mut stream_errors
        ));
        let frame = Bytes::from_static(&[1; 960]);
        devices.capture(frame.clone());
        assert!(futures_util::poll!(&mut test).is_pending());
        let played = devices.speaker.as_ref().unwrap().try_recv().unwrap();
        assert_eq!(played, Some(frame));

        end(&mut devices);
        tokio::time::timeout(Duration::from_secs(5), test)
            .await
            .expect("the audio test ends")
    }

    /// MEDIAX-03: a minute of audio arrives while the output processor is stalled.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stalled_speaker_holds_at_most_a_second_of_audio() {
        for (sample_rate, frames) in [(16_000, 33), (48_000, 100), (96_000, 200)] {
            let (release, blocked) = kanal::unbounded();
            let entered = Arc::new(AtomicBool::new(false));
            let speaker = BlockedSpeaker {
                release: blocked,
                entered: entered.clone(),
            };
            let host = MockAudioHost::new(MockAudioInput::default(), 48_000, speaker, 48_000);
            let controls = AudioControls::new(&crate::types::CodecConfig::new(false, false, 5.0));
            let devices = AudioDevices::new(host, Arc::new(controls), &CallSlot::default());
            let mut output = devices
                .setup_output(
                    iroh::SecretKey::generate().public(),
                    sample_rate as f64,
                    false,
                    &StatisticsCollectorState::new(None),
                    Arc::default(),
                    unbounded_channel().0,
                )
                .await
                .unwrap();
            let sender = output.sender();
            let send = || {
                sender
                    .try_send(Bytes::from_static(&[1; 960]))
                    .expect("a full queue must not look like a closed one")
            };

            while !entered.load(Relaxed) {
                send();
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            for _ in 0..6_000 {
                send();
            }

            assert_eq!(sender.len(), frames, "at {sample_rate} Hz");
            drop(release);
        }
    }

    #[test]
    fn a_microphone_nobody_reads_drops_new_frames_and_keeps_running() {
        let limit = live_queue_frames(48_000);
        let (sender, receiver) = kanal::bounded_async(limit);
        let sink = KanalSink::new(sender);
        for frame in 0..=limit {
            let frame = Bytes::from(frame.to_be_bytes().to_vec());
            assert!(sink.send(frame).is_ok(), "a full queue is not an error");
        }

        assert_eq!(receiver.len(), limit);
        let receiver = receiver.to_sync();
        let first = receiver.recv().unwrap();
        assert_eq!(first, 0_usize.to_be_bytes().as_slice(), "the order is kept");
        drop(receiver);
        assert!(sink.send(Bytes::new()).is_err());
    }

    #[tokio::test]
    async fn peers_accept_the_header_whatever_bits_the_frontend_sets() {
        let controls = Arc::new(AudioControls::new(&crate::types::CodecConfig::default()));
        let speaker = BlockedSpeaker {
            release: kanal::unbounded().1,
            entered: Arc::default(),
        };
        let host = MockAudioHost::new(MockAudioInput::default(), 48_000, speaker, 48_000);
        let devices = AudioDevices::new(host, Arc::clone(&controls), &CallSlot::default());

        let mut announced = Vec::new();
        for bits in [
            f32::NAN,
            f32::NEG_INFINITY,
            0.0,
            1.9,
            2.0,
            6.5,
            8.0,
            8.1,
            f32::INFINITY,
        ] {
            controls.set_codec_config(crate::types::CodecConfig::new(true, true, bits));
            let plan = devices.plan_call_capture(None).await.unwrap();
            assert!(plan.header().is_valid(), "{bits} bits: {:?}", plan.header());
            announced.push(plan.header().residual_bits);
        }
        assert_eq!(announced, [2.0, 2.0, 2.0, 2.0, 2.0, 6.5, 8.0, 8.0, 8.0]);
    }

    #[tokio::test]
    async fn an_audio_test_ends_without_an_error_unless_a_stream_reported_one() {
        let endings: [(&str, Ending); 5] = [
            ("the user", |devices| devices.end_test.notify_one()),
            ("the teardown", |devices| devices.cancel.cancel()),
            ("the microphone", |devices| devices.microphone = None),
            ("the speaker", |devices| {
                devices.speaker = None;
                devices.capture(Bytes::from_static(&[2; 960]));
            }),
            ("the user when no stream can fail any more", |devices| {
                devices.errors = None;
                devices.end_test.notify_one();
            }),
        ];
        for (name, end) in endings {
            let result = audio_test_ended_by(end).await;
            assert!(result.is_ok(), "ended by {name}: {result:?}");
        }

        let error = audio_test_ended_by(|devices| {
            devices.report_failure();
            devices.end_test.notify_one();
        })
        .await
        .unwrap_err();
        assert!(
            error.to_string().contains("headphones unplugged"),
            "{error}"
        );
    }

    /// The speaker's thread can report its failure and close its queue just after the test
    /// has looked for errors. Here that is the moment when the queue refuses a frame.
    #[tokio::test]
    async fn an_audio_test_reports_a_failure_that_it_notices_by_the_closed_speaker() {
        let error = audio_test_ended_by(|devices| {
            devices.speaker = None;
            let errors = devices.errors.take().unwrap();
            devices.capture(Bytes::from_owner(ReportsWhenDropped(errors)));
        })
        .await
        .unwrap_err();

        assert!(
            error.to_string().contains("headphones unplugged"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_stream_that_fails_when_nobody_reads_errors_ends_the_call() {
        let speaker = telepathy_audio::devices::MockAudioOutput;
        let host = MockAudioHost::new(EndedMicrophone, 48_000, speaker, 48_000);
        let controls = Arc::new(AudioControls::new(&crate::types::CodecConfig::default()));
        let devices = AudioDevices::new(host, controls, &CallSlot::default());
        let plan = devices.plan_call_capture(None).await.unwrap();
        let end_call = Arc::new(Notify::new());
        // The reader has to be gone before the microphone opens, which is when it fails.
        let (errors, nobody_reads) = unbounded_channel();
        drop(nobody_reads);

        let _input = devices
            .setup_input(
                CallId(1),
                &plan,
                (false, false, 5.0),
                &StatisticsCollectorState::new(None),
                &end_call,
                errors,
            )
            .await
            .unwrap();

        tokio::time::timeout(Duration::from_secs(5), end_call.notified())
            .await
            .expect("the call ends");
    }
}
