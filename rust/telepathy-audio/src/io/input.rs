//! Audio capture.
//!
//! ```rust,no_run
//! use telepathy_audio::devices::CpalAudioHost;
//! use telepathy_audio::io::AudioInputBuilder;
//!
//! let host = CpalAudioHost::new();
//! let input = AudioInputBuilder::new()
//!     .callback(|data| println!("Received {} bytes", data.len()))
//!     .build(&host)
//!     .unwrap();
//! ```

use crate::devices::AudioHost;
use crate::error::{ConfigError, Error};
use crate::internal::processor::input_processor;
use crate::internal::state::InputProcessorState;
use crate::internal::thread::{self, JoinHandle};
use crate::internal::traits::AudioInput;
use crate::io::StreamErrorCallback;
use crate::io::traits::AudioDataSink;
use crate::io::{ProcessorEnd, ProcessorExitCallback};
#[cfg(target_family = "wasm")]
use crate::platform::web_audio::WebAudioWrapper;
use crate::sea::encoder::{EncoderSettings, MAX_VBR_EFFORT, SeaEncoder};
use atomic_float::AtomicF32;
use bytes::Bytes;
use nnnoiseless::{DenoiseState, RnnModel};
use std::sync::Arc;
#[cfg(not(target_family = "wasm"))]
use std::sync::Condvar;
use std::sync::atomic::AtomicBool;

struct AudioInputConfig {
    device_id: Option<String>,
    denoise_model: Option<RnnModel>,
    volume: f32,
    rms_threshold: f32,
    codec_enabled: bool,
    codec_mode: CodecBitrateMode,
    codec_residual_bits: f32,
    codec_vbr_effort: u8,
    error_callback: Option<StreamErrorCallback>,
    output_sample_rate: Option<u32>,
}

impl Default for AudioInputConfig {
    fn default() -> Self {
        Self {
            device_id: None,
            denoise_model: None,
            volume: 1.0,
            rms_threshold: 0.0,
            codec_enabled: false,
            codec_mode: CodecBitrateMode::Cbr,
            codec_residual_bits: 5.0,
            codec_vbr_effort: 0,
            error_callback: None,
            output_sample_rate: None,
        }
    }
}

/// Configures and starts an input stream.
pub struct AudioInputBuilder<S>
where
    S: AudioDataSink,
{
    config: AudioInputConfig,
    sink: Option<S>,
    shared_input_volume: Option<Arc<AtomicF32>>,
    shared_rms_threshold: Option<Arc<AtomicF32>>,
    shared_muted: Option<Arc<AtomicBool>>,
    shared_rms: Option<Arc<AtomicF32>>,
    on_exit: Option<ProcessorExitCallback>,
    #[cfg(target_family = "wasm")]
    web_audio_wrapper: Option<WebAudioWrapper>,
}

impl AudioInputBuilder<Box<dyn Fn(Bytes) + Send + 'static>> {
    pub fn new() -> Self {
        AudioInputBuilder {
            config: AudioInputConfig::default(),
            sink: None,
            shared_input_volume: None,
            shared_rms_threshold: None,
            shared_muted: None,
            shared_rms: None,
            on_exit: None,
            #[cfg(target_family = "wasm")]
            web_audio_wrapper: None,
        }
    }
}

impl Default for AudioInputBuilder<Box<dyn Fn(Bytes) + Send + 'static>> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S> AudioInputBuilder<S>
where
    S: AudioDataSink,
{
    /// `None` selects the default input device.
    pub fn device(mut self, device_id: Option<String>) -> Self {
        self.config.device_id = device_id;
        self
    }

    /// Enables noise suppression, which always outputs 48 kHz.
    pub fn denoise(mut self, model: RnnModel) -> Self {
        self.config.output_sample_rate = None;
        self.config.denoise_model = Some(model);
        self
    }

    /// Sets the volume as a linear gain. The default is 1.0.
    pub fn volume(mut self, volume: f32) -> Self {
        self.config.volume = volume;
        self
    }

    /// Sets the RMS level, for samples in the i16 range, below which audio counts
    /// as silence and is not sent. The default of 0.0 sends everything.
    pub fn rms_threshold(mut self, threshold: f32) -> Self {
        self.config.rms_threshold = threshold;
        self
    }

    /// Reads the volume from this atomic while the stream runs, and ignores
    /// [`volume`](Self::volume).
    pub fn input_volume_shared(mut self, volume: &Arc<AtomicF32>) -> Self {
        self.shared_input_volume = Some(volume.clone());
        self
    }

    /// Reads the threshold from this atomic while the stream runs, and ignores
    /// [`rms_threshold`](Self::rms_threshold).
    pub fn rms_threshold_shared(mut self, threshold: &Arc<AtomicF32>) -> Self {
        self.shared_rms_threshold = Some(threshold.clone());
        self
    }

    /// Reads the mute state from this atomic while the stream runs.
    pub fn muted_shared(mut self, muted: &Arc<AtomicBool>) -> Self {
        self.shared_muted = Some(muted.clone());
        self
    }

    /// Keeps the highest RMS level in this atomic until the reader resets it. The
    /// level is for samples in the i16 range.
    pub fn rms_shared(mut self, shared: &Arc<AtomicF32>) -> Self {
        self.shared_rms = Some(shared.clone());
        self
    }

    /// Encodes the frames. `residual_bits` goes from 1.0 to 8.0, and higher
    /// values give better quality and larger frames.
    pub fn codec(mut self, mode: CodecBitrateMode, residual_bits: f32) -> Self {
        self.config.codec_enabled = true;
        self.config.codec_mode = mode;
        self.config.codec_residual_bits = residual_bits;
        self
    }

    /// Sets the VBR encoder effort, from 0 (the default) to [`MAX_VBR_EFFORT`].
    /// Higher values take more encode time for better quality at the same
    /// bitrate, and
    /// [`RECOMMENDED_VBR_EFFORT`](crate::sea::encoder::RECOMMENDED_VBR_EFFORT)
    /// suits live calls. Decoders need no matching setting.
    pub fn codec_vbr_effort(mut self, effort: u8) -> Self {
        self.config.codec_vbr_effort = effort.min(MAX_VBR_EFFORT);
        self
    }

    /// Sets a callback for stream errors, which replaces the default error log.
    pub fn on_error<F>(mut self, callback: F) -> Self
    where
        F: FnMut(cpal::Error) + Send + 'static,
    {
        self.config.error_callback = Some(Box::new(callback));
        self
    }

    /// Sets a callback that hears how the processor thread ended, before the
    /// sink closes. Until the handle is dropped, every ending but
    /// [`ProcessorEnd::ChannelClosed`] means that capture has failed.
    pub fn on_exit<F>(mut self, callback: F) -> Self
    where
        F: FnOnce(Result<ProcessorEnd, Error>) + Send + 'static,
    {
        self.on_exit = Some(Box::new(callback));
        self
    }

    /// Sets the output sample rate in Hz. It has no effect with noise
    /// suppression, which needs 48 kHz.
    pub fn output_sample_rate(mut self, sample_rate: u32) -> Self {
        if self.config.denoise_model.is_none() {
            self.config.output_sample_rate = Some(sample_rate);
        }
        self
    }

    /// Sets the microphone. The web needs one before [`build`](Self::build).
    #[cfg(target_family = "wasm")]
    pub fn web_audio_wrapper(mut self, wrapper: WebAudioWrapper) -> Self {
        self.web_audio_wrapper = Some(wrapper);
        self
    }

    /// Sets the callback that receives each processed frame.
    pub fn callback<G>(self, callback: G) -> AudioInputBuilder<Box<dyn Fn(Bytes) + Send + 'static>>
    where
        G: Fn(Bytes) + Send + 'static,
    {
        AudioInputBuilder {
            config: self.config,
            sink: Some(Box::new(callback)),
            shared_input_volume: self.shared_input_volume,
            shared_rms_threshold: self.shared_rms_threshold,
            shared_muted: self.shared_muted,
            shared_rms: self.shared_rms,
            on_exit: self.on_exit,
            #[cfg(target_family = "wasm")]
            web_audio_wrapper: self.web_audio_wrapper,
        }
    }

    /// Sets the sink that receives each processed frame.
    pub fn sink<T: AudioDataSink>(self, sink: T) -> AudioInputBuilder<T> {
        AudioInputBuilder {
            config: self.config,
            sink: Some(sink),
            shared_input_volume: self.shared_input_volume,
            shared_rms_threshold: self.shared_rms_threshold,
            shared_muted: self.shared_muted,
            shared_rms: self.shared_rms,
            on_exit: self.on_exit,
            #[cfg(target_family = "wasm")]
            web_audio_wrapper: self.web_audio_wrapper,
        }
    }

    fn build_common<I: AudioInput + Send + 'static>(
        self,
        processor_input: I,
        input_rate: u32,
    ) -> Result<InputBuildContext, Error> {
        let input_volume = self
            .shared_input_volume
            .unwrap_or_else(|| Arc::new(AtomicF32::new(self.config.volume)));
        let rms_threshold = self
            .shared_rms_threshold
            .unwrap_or_else(|| Arc::new(AtomicF32::new(self.config.rms_threshold)));
        let muted = self
            .shared_muted
            .unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
        let rms_sender = self.shared_rms.unwrap_or_default();
        let sink = self
            .sink
            .ok_or(Error::Config(ConfigError::MissingDataSink))?;

        let denoiser = self.config.denoise_model.map(DenoiseState::from_model);
        let state = InputProcessorState::new(&input_volume, &rms_threshold, &muted, rms_sender);
        let output_rate = if denoiser.is_some() {
            48_000
        } else {
            self.config.output_sample_rate.unwrap_or(input_rate)
        };
        let encoder = if self.config.codec_enabled {
            Some(SeaEncoder::new(
                1,
                output_rate,
                EncoderSettings {
                    residual_bits: self.config.codec_residual_bits,
                    vbr: matches!(self.config.codec_mode, CodecBitrateMode::Vbr),
                    vbr_residual_beam_width: self.config.codec_vbr_effort,
                    ..Default::default()
                },
            )?)
        } else {
            None
        };

        let processor_handle = thread::spawn_processor("input", sink, self.on_exit, move |sink| {
            input_processor(
                processor_input,
                sink,
                input_rate as usize,
                output_rate as usize,
                denoiser,
                state,
                encoder,
            )
        })?;

        Ok(InputBuildContext { processor_handle })
    }

    /// Opens the input device and starts processing. This needs a
    /// [`callback`](Self::callback) or a [`sink`](Self::sink).
    #[cfg(not(target_family = "wasm"))]
    pub fn build<I>(
        mut self,
        host: &impl AudioHost<InputStream = I>,
    ) -> Result<AudioInputHandle<I>, Error>
    where
        I: Send + 'static,
    {
        if self.sink.is_none() {
            return Err(Error::Config(ConfigError::MissingDataSink));
        }

        let error_callback = self.config.error_callback.take();
        let (processor_input, input_rate, stream) =
            host.open_input(self.config.device_id.as_deref(), error_callback)?;
        let context = self.build_common(processor_input, input_rate)?;

        Ok(AudioInputHandle {
            _stream: Some(stream),
            _processor_handle: Some(context.processor_handle),
        })
    }

    /// Starts processing the microphone from
    /// [`web_audio_wrapper`](Self::web_audio_wrapper). This needs a
    /// [`callback`](Self::callback) or a [`sink`](Self::sink). The host is unused
    /// and matches the native signature.
    #[cfg(target_family = "wasm")]
    pub fn build<I>(
        mut self,
        _host: &impl AudioHost<InputStream = I>,
    ) -> Result<AudioInputHandle<I>, Error> {
        if self.sink.is_none() {
            return Err(Error::Config(ConfigError::MissingDataSink));
        }

        let Some(mut web_audio) = self.web_audio_wrapper.take() else {
            return Err(Error::Config(ConfigError::MissingWebAudioWrapper));
        };

        let input_sample_rate = web_audio.sample_rate();
        let processor_input = web_audio.get_input();

        let context = self.build_common(processor_input, input_sample_rate)?;

        web_audio.resume();

        Ok(AudioInputHandle {
            _stream: None,
            _web_audio: Some(web_audio),
            _processor_handle: Some(context.processor_handle),
        })
    }
}

struct InputBuildContext {
    processor_handle: JoinHandle<()>,
}

/// A running input stream. Dropping it closes the stream, which ends the
/// processor thread without waiting for it.
pub struct AudioInputHandle<S> {
    _stream: Option<S>,
    #[cfg(target_family = "wasm")]
    _web_audio: Option<WebAudioWrapper>,
    _processor_handle: Option<JoinHandle<()>>,
}

/// Codec bit rate mode for input encoding.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CodecBitrateMode {
    /// Constant bit rate encoding.
    #[default]
    Cbr,
    /// Variable bit rate encoding.
    Vbr,
}

/// Feeds the input ring from the device callback without taking a lock. Dropping
/// it ends the stream.
#[cfg(not(target_family = "wasm"))]
pub(crate) struct RingBufferSender {
    producer: Option<rtrb::Producer<f32>>,
    notify: Arc<Condvar>,
}

#[cfg(not(target_family = "wasm"))]
impl RingBufferSender {
    pub(crate) fn new(producer: rtrb::Producer<f32>, notify: Arc<Condvar>) -> Self {
        Self {
            producer: Some(producer),
            notify,
        }
    }

    /// Writes as many of the `len` samples as fit in the ring and wakes the reader. The
    /// rest are dropped.
    pub(crate) fn write(&mut self, len: usize, samples: impl Iterator<Item = f32>) {
        let Some(producer) = self.producer.as_mut() else {
            return;
        };
        let Ok(chunk) = producer.write_chunk_uninit(len.min(producer.slots())) else {
            return;
        };
        chunk.fill_from_iter(samples);
        self.notify.notify_one();
    }
}

#[cfg(not(target_family = "wasm"))]
impl Drop for RingBufferSender {
    fn drop(&mut self) {
        // Abandon first, then notify: a reader woken in between would
        // otherwise see a live producer and park again (audio-1).
        drop(self.producer.take());
        self.notify.notify_one();
    }
}
