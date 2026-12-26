use crate::internal::Result;
use crate::internal::call::slot::{CallSlot, CallSlotSnapshot};
use crate::internal::error::AudioStreamError;
use crate::internal::media::{AudioControls, EarlyCallState, StatisticsCollectorState};
use crate::internal::messages::AudioHeader;
use crate::internal::room::RoomRegistry;
use bytes::Bytes;
use iroh::PublicKey;
use kanal::AsyncReceiver;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
#[cfg(target_family = "wasm")]
use telepathy_audio::WebAudioWrapper;
use telepathy_audio::devices::AudioHost;
use telepathy_audio::internal::buffer_pool::PooledBuffer;
use telepathy_audio::io::{
    AudioDataSink, AudioDataSource, AudioInputBuilder, AudioInputHandle, AudioOutputBuilder,
    AudioOutputHandle, CodecBitrateMode, traits::ClosedOrFailed,
};
use telepathy_audio::{CpalError, CpalErrorKind};
use tokio::select;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, error::TryRecvError};
use tokio_util::sync::CancellationToken;
use tracing::{error, warn};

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
    pub(crate) fn install(&self, call_slot: &CallSlot, owner: CallSlotSnapshot) -> Result<()> {
        #[cfg(target_family = "wasm")]
        {
            let staged = self
                .staged
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(input) = staged {
                call_slot.install_web_input(owner, input)?;
            }
        }
        Ok(())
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

    /// helper method to set up audio input stack using the telepathy-audio library
    ///
    /// `owner` is the call slot this input belongs to.
    #[cfg_attr(not(target_family = "wasm"), expect(unused_variables))]
    pub(crate) async fn setup_input(
        &self,
        owner: CallSlotSnapshot,
        codec_options: (bool, bool, f32),
        statistics_state: &StatisticsCollectorState,
        end_call: &Arc<Notify>,
        stream_error: UnboundedSender<AudioStreamError>,
    ) -> Result<InputHelper<H::InputStream>> {
        let audio = &self.controls;
        let (codec_enabled, vbr, residual_bits) = codec_options;
        // Channel for receiving processed audio data
        let (sender, receiver) = kanal::unbounded_async();
        let input_end_call = end_call.clone();

        let input_device_id = audio.input_device.lock().await.clone();

        let mut builder = AudioInputBuilder::new()
            .device(input_device_id)
            .input_volume_shared(audio.get_input_volume())
            .rms_threshold_shared(audio.get_rms_threshold())
            .muted_shared(&audio.muted)
            .rms_shared(&statistics_state.input_rms)
            .on_error(move |error| {
                if is_stream_diagnostic(&error) {
                    warn!(error = %error, "input_stream_diagnostic");
                    return;
                }
                error!(error = %error, "input_stream_error");
                report_stream_error(
                    &stream_error,
                    &input_end_call,
                    AudioStreamError::input(error.to_string()),
                );
            })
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
                .codec_vbr_effort(audio.codec_config.vbr_effort());
        }

        if audio.denoise.load(Relaxed) {
            builder = builder.denoise(audio.denoise_model.read().await.clone());
        }

        #[cfg(target_family = "wasm")]
        {
            // `setup_call` opens the input for every call kind, so it is
            // present here; a call that reaches this without it ends with an
            // input error instead of a panic that would take down the app.
            let wrapper = self
                .call_slot
                .take_web_input(owner)?
                .ok_or_else(web_input_missing)?;

            builder = builder.web_audio_wrapper(wrapper);
        }

        Ok(InputHelper::new(builder.build(&self.host)?, receiver))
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
        let (sender, receiver) = kanal::unbounded();
        // Get the shared volume multiplier
        let output_volume = audio.output_volume_for_peer(peer)?;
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
            .on_error(move |error| {
                if is_stream_diagnostic(&error) {
                    warn!(error = %error, "output_stream_diagnostic");
                    return;
                }
                error!(error = %error, "output_stream_error");
                report_stream_error(
                    &stream_error,
                    &end_call,
                    AudioStreamError::output(error.to_string()),
                );
            })
            .build(&self.host)?;

        Ok(OutputHelper::new(handle, sender))
    }

    /// helper method to set up EarlyCallState
    ///
    /// `owner` is the call slot the setup is for. A member's leg of a room call
    /// passes none, because the room owns the slot and its input.
    #[cfg_attr(not(target_family = "wasm"), expect(unused_variables))]
    pub(crate) async fn setup_call(
        &self,
        peer: PublicKey,
        owner: Option<CallSlotSnapshot>,
    ) -> Result<EarlyCallState> {
        // The web build opens the microphone here, except for an outgoing start,
        // which installed it already. A failure (no device, permission refused)
        // is a setup error the caller already reports.
        #[cfg(target_family = "wasm")]
        let input_sample_rate = self.ensure_web_input(owner).await?;

        let audio = &self.controls;
        // rnnoise requires a 48kHz sample rate
        let sample_rate = if audio.denoise.load(Relaxed) {
            48_000
        } else {
            cfg_if::cfg_if! {
                if #[cfg(target_family = "wasm")] {
                    input_sample_rate
                } else {
                    let device_id = audio.input_device.lock().await;
                    self.host.input_sample_rate(device_id.as_deref())?
                }
            }
        };

        Ok(EarlyCallState {
            peer,
            local_configuration: AudioHeader {
                sample_rate,
                codec_enabled: audio.codec_config.enabled.load(Relaxed),
                vbr: audio.codec_config.vbr.load(Relaxed),
                residual_bits: audio.codec_config.residual_bits.load(Relaxed) as f64,
            },
            remote_configuration: AudioHeader::default(),
        })
    }

    /// Opens the microphone for `owner` unless the call slot already holds one,
    /// and returns its sample rate. Without an owner the microphone closes again
    /// once its rate is known. An owner that lost the slot meanwhile gets no
    /// error: its negotiation checks that itself and ends as the loss requires.
    #[cfg(target_family = "wasm")]
    async fn ensure_web_input(&self, owner: Option<CallSlotSnapshot>) -> Result<u32> {
        if let Some(sample_rate) = self.call_slot.web_input_sample_rate()? {
            return Ok(sample_rate);
        }
        let wrapper = open_web_input().await?;
        let sample_rate = wrapper.sample_rate as u32;
        if let Some(owner) = owner {
            self.call_slot.install_web_input(owner, wrapper)?;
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

impl<H: AudioHost> AudioDevices<H> {
    /// The early state of a direct call or audio test. While a room is live its
    /// state is reused, so the call keeps the room's sample rate and codec.
    pub(crate) async fn setup_direct_call(
        &self,
        rooms: &RoomRegistry,
        peer: PublicKey,
        owner: Option<CallSlotSnapshot>,
    ) -> Result<EarlyCallState> {
        if let Some(mut state) = rooms.early_state().await {
            state.peer = peer;
            return Ok(state);
        }
        self.setup_call(peer, owner).await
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

fn report_stream_error(
    sender: &UnboundedSender<AudioStreamError>,
    end_call: &Notify,
    error: AudioStreamError,
) {
    let sent = sender.send(error).is_ok();
    if !sent {
        end_call.notify_one();
    }
}

pub(crate) struct OutputHelper<O> {
    _handle: AudioOutputHandle<O>,
    sender: Option<kanal::Sender<Bytes>>,
}

impl<O> OutputHelper<O> {
    /// Creates a new OutputHelper and stores the handle in the shared storage
    fn new(handle: AudioOutputHandle<O>, sender: kanal::Sender<Bytes>) -> Self {
        Self {
            _handle: handle,
            sender: Some(sender),
        }
    }

    pub(crate) fn sender(&mut self) -> kanal::Sender<Bytes> {
        self.sender.take().expect("sender already taken")
    }
}

pub(crate) struct InputHelper<I> {
    _handle: AudioInputHandle<I>,
    receiver: Option<kanal::AsyncReceiver<PooledBuffer>>,
}

impl<I> InputHelper<I> {
    /// Creates a new InputHelper and stores the handle in the shared storage
    fn new(handle: AudioInputHandle<I>, receiver: kanal::AsyncReceiver<PooledBuffer>) -> Self {
        Self {
            _handle: handle,
            receiver: Some(receiver),
        }
    }

    pub(crate) fn receiver(&mut self) -> kanal::AsyncReceiver<PooledBuffer> {
        self.receiver.take().expect("receiver already taken")
    }
}

/// An `AudioDataSink` backed by a `kanal` channel.
struct KanalSink {
    sender: kanal::Sender<PooledBuffer>,
}

impl KanalSink {
    fn new(sender: kanal::AsyncSender<PooledBuffer>) -> Self {
        Self {
            sender: sender.to_sync(),
        }
    }
}

impl AudioDataSink for KanalSink {
    fn send(&self, data: PooledBuffer) -> std::result::Result<(), ClosedOrFailed> {
        self.sender.send(data).map_err(|_| ClosedOrFailed::Closed)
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

    fn try_recv(&self) -> std::result::Result<Option<Bytes>, ClosedOrFailed> {
        self.receiver.try_recv().map_err(|_| ClosedOrFailed::Closed)
    }
}

/// Used for audio tests, plays the input into the output
pub(crate) async fn loopback(
    input_receiver: AsyncReceiver<PooledBuffer>,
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
                    if output_sender.try_send(message.clone_inner().freeze()).is_err() {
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
pub(crate) fn configure_audio_session() {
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
pub(crate) fn deactivate_audio_session() {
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
