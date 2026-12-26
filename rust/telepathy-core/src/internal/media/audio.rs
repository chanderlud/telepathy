use crate::internal::Result;
use crate::internal::call::slot::{CallId, CallSlot};
use crate::internal::error::{AudioStreamDirection, AudioStreamError};
use crate::internal::media::{AudioControls, CapturePlan, CodecOptions, StatisticsCollectorState};
use crate::internal::messages::AudioHeader;
use bytes::Bytes;
use iroh::PublicKey;
use kanal::AsyncReceiver;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
#[cfg(target_family = "wasm")]
use telepathy_audio::WebAudioWrapper;
use telepathy_audio::devices::AudioHost;
use telepathy_audio::io::{
    AudioDataSink, AudioDataSource, AudioInputBuilder, AudioInputHandle, AudioOutputBuilder,
    AudioOutputHandle, CodecBitrateMode, ProcessorEnd, traits::ClosedOrFailed,
};
use telepathy_audio::{CpalError, CpalErrorKind, FRAME_SIZE};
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

/// Device access for a call or room. Workers share live controls without
/// retaining the runtime or session directory.
#[derive(Clone)]
pub(crate) struct AudioDevices<H> {
    host: H,
    pub(crate) controls: Arc<AudioControls>,
    /// Holds the web build's microphone until the owning call's audio starts.
    #[cfg(target_family = "wasm")]
    call_slot: CallSlot,
}

/// The error a call gets when the web build has no microphone input to use.
#[cfg(target_family = "wasm")]
fn web_input_missing() -> crate::internal::error::Error {
    crate::internal::error::ErrorKind::AudioInputStream("no microphone input is open".to_string())
        .into()
}

/// Opens the microphone, which waits for as long as the browser's prompt stays open.
/// If the caller stops waiting, a microphone that opens later closes at once.
///
/// The browser calls behind `WebAudioWrapper::new` are not `Send`, and the session
/// that sets up an incoming call runs on a `Send` task, so the wrapper is opened on
/// a local task and handed back over a channel.
#[cfg(target_family = "wasm")]
async fn open_web_input() -> Result<WebAudioWrapper> {
    let (opened, receiver) = tokio::sync::oneshot::channel();
    crate::internal::runtime::spawn_local_task(async move {
        let _ = opened.send(WebAudioWrapper::new().await);
    });
    Ok(receiver.await.map_err(|_| web_input_missing())??)
}

/// Audio input a public start opened before its directory turn. The turn
/// that acquires the call slot also installs it there, before it notifies the
/// session, so the session never sets up a call without it. An input that was
/// never installed closes when the start drops it. Native builds open their
/// input during call setup and stage nothing.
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

impl<H: AudioHost> AudioDevices<H> {
    #[cfg_attr(not(target_family = "wasm"), expect(unused_variables))]
    pub(crate) fn new(host: H, controls: Arc<AudioControls>, call_slot: &CallSlot) -> Self {
        Self {
            host,
            controls,
            #[cfg(target_family = "wasm")]
            call_slot: call_slot.clone(),
        }
    }

    pub(crate) fn list(&self) -> Result<telepathy_audio::devices::AudioDeviceList> {
        Ok(self.host.list_all_devices()?)
    }

    /// Opens the input stream that `plan` describes.
    ///
    /// `owner` is the call slot this input belongs to.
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
        // Channel for receiving processed audio data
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
            // `plan_capture` opens the input for every call kind, so it is
            // present here; a call that reaches this without it ends with an
            // input error instead of a panic that would take down the app.
            let wrapper = self
                .call_slot
                .take_web_input(owner)
                .ok_or_else(web_input_missing)?;

            builder = builder.web_audio_wrapper(wrapper);
        }

        let handle = builder.build(&self.host)?;
        Ok(InputHelper::new(retirement, handle, receiver))
    }

    /// helper method to set up audio output stack using the telepathy-audio library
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
        // Create the input channel
        let (sender, receiver) = kanal::bounded(live_queue_frames(remote_sample_rate as u32));
        // Get the shared volume multiplier
        let output_volume = audio.output_volume_for_peer(peer)?;
        let reporter = StreamReporter::new(AudioStreamDirection::Output, stream_error, end_call);
        let exit_reporter = reporter.clone();
        let retirement = reporter.retirement();
        // Create the audio output using the builder
        let handle = AudioOutputBuilder::new()
            .source(KanalSource::new(receiver))
            .device(device_id)
            .sample_rate(remote_sample_rate as u32)
            .output_volume_shared(&output_volume)
            .deafened_shared(&audio.deafened)
            .rms_shared(&statistics_state.output_rms)
            .loss_shared(&statistics_state.loss)
            .codec(codec_enabled)
            .on_error(move |error| reporter.device_error(&error))
            .on_exit(move |exit| exit_reporter.processor_exit(exit))
            .build(&self.host)?;

        Ok(OutputHelper::new(retirement, handle, sender))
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
        // The web build opens the microphone here, except for an outgoing start,
        // which installed it already. A failure (no device, permission refused)
        // is a setup error the caller already reports.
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
            let device_rate = self.host.input_sample_rate(input_device.as_deref())?;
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

    /// Opens the microphone for `owner` unless the call slot already holds one,
    /// and returns its sample rate. Without an owner the microphone closes again
    /// once its rate is known. An owner that lost the slot meanwhile gets no
    /// error: its negotiation checks that itself and ends as the loss requires.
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

/// cpal delivers some conditions through the stream error callback while the
/// stream keeps running, so they are logged instead of ending the call or audio
/// test. `RealtimeDenied` means the audio thread could not get real-time
/// scheduling and continues at normal priority. `Xrun` means the stream missed
/// a buffer deadline (for example a WASAPI capture packet flagged as a data
/// discontinuity) and dropped or repeated some samples before carrying on.
fn is_stream_diagnostic(error: &CpalError) -> bool {
    matches!(
        error.kind(),
        CpalErrorKind::RealtimeDenied | CpalErrorKind::Xrun
    )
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

pub(crate) struct OutputHelper<O> {
    /// Declared first, so the stream is retired before its device closes.
    _retirement: StreamRetirement,
    _handle: AudioOutputHandle<O>,
    sender: Option<kanal::Sender<Bytes>>,
}

impl<O> OutputHelper<O> {
    /// Creates a new OutputHelper and stores the handle in the shared storage
    fn new(
        retirement: StreamRetirement,
        handle: AudioOutputHandle<O>,
        sender: kanal::Sender<Bytes>,
    ) -> Self {
        Self {
            _retirement: retirement,
            _handle: handle,
            sender: Some(sender),
        }
    }

    pub(crate) fn sender(&mut self) -> kanal::Sender<Bytes> {
        self.sender.take().expect("sender already taken")
    }
}

pub(crate) struct InputHelper<I> {
    /// Declared first, so the stream is retired before its device closes.
    _retirement: StreamRetirement,
    _handle: AudioInputHandle<I>,
    receiver: Option<kanal::AsyncReceiver<Bytes>>,
}

impl<I> InputHelper<I> {
    /// Creates a new InputHelper and stores the handle in the shared storage
    fn new(
        retirement: StreamRetirement,
        handle: AudioInputHandle<I>,
        receiver: kanal::AsyncReceiver<Bytes>,
    ) -> Self {
        Self {
            _retirement: retirement,
            _handle: handle,
            receiver: Some(receiver),
        }
    }

    pub(crate) fn receiver(&mut self) -> kanal::AsyncReceiver<Bytes> {
        self.receiver.take().expect("receiver already taken")
    }
}

/// How many frames can wait between an audio processor and the network: a second of audio.
/// Older audio is not worth playing, so new frames are dropped until the reader catches up.
fn live_queue_frames(sample_rate: u32) -> usize {
    (sample_rate as usize / FRAME_SIZE).max(1)
}

/// An `AudioDataSink` backed by a `kanal` channel.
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

/// An `AudioDataSource` backed by a `kanal` channel.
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

/// The device's audio session, which is active until this is dropped. Only iOS has
/// one. Take it before the streams open, so a failed setup gives it back.
pub(crate) struct AudioSession(());

impl AudioSession {
    pub(crate) fn activate() -> Self {
        #[cfg(target_os = "ios")]
        configure_audio_session();
        Self(())
    }
}

impl Drop for AudioSession {
    fn drop(&mut self) {
        #[cfg(target_os = "ios")]
        deactivate_audio_session();
    }
}

#[cfg(target_os = "ios")]
fn configure_audio_session() {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    use objc2_foundation::ns_string;

    unsafe {
        let av_audio_session: *mut AnyObject = msg_send![class!(AVAudioSession), sharedInstance];

        // set category to `AVAudioSessionCategoryPlayAndRecord`
        let category = ns_string!("AVAudioSessionCategoryPlayAndRecord");
        let mode = ns_string!("AVAudioSessionModeDefault");
        let error: *mut AnyObject = std::ptr::null_mut();

        let success: Bool = msg_send![av_audio_session, setCategory: category,
            mode: mode,
            options: 0_u64,
            error: &error];

        if success == Bool::NO {
            tracing::error!("Failed to set AVAudioSession category.");
        }

        let override_output: *mut AnyObject = msg_send![class!(AVAudioSession), sharedInstance];
        let _: Bool = msg_send![override_output, overrideOutputAudioPort: 1_u64, error: &error];

        // Activate the audio session
        let success: Bool = msg_send![av_audio_session, setActive: Bool::YES, error: &error];

        if success == Bool::NO {
            tracing::error!("Failed to activate AVAudioSession.");
        }
    }
}

#[cfg(target_os = "ios")]
fn deactivate_audio_session() {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};

    unsafe {
        let av_audio_session: *mut AnyObject = msg_send![class!(AVAudioSession), sharedInstance];

        let error: *mut AnyObject = std::ptr::null_mut();
        let success: Bool = msg_send![av_audio_session, setActive: Bool::NO, error: &error];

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
}
