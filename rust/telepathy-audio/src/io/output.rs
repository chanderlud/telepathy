use crate::devices::AudioHost;
use crate::error::{ConfigError, Error};
use crate::io::StreamErrorCallback;
use crate::io::traits::AudioDataSource;
use crate::io::{ProcessorEnd, ProcessorExitCallback};
use crate::platform::thread::{self, JoinHandle};
use crate::processor::{DecodeFrames, NETWORK_FRAME, OutputProcessorState, process_output};
use crate::sea::codec::file::SeaFileHeader;
use crate::sea::decoder::SeaDecoder;
use atomic_float::AtomicF32;
use nnnoiseless::FRAME_SIZE;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize};

struct AudioOutputConfig {
    device_id: Option<String>,
    sample_rate: u32,
    volume: f32,
    codec_enabled: bool,
    tagged: bool,
    error_callback: Option<StreamErrorCallback>,
}

impl Default for AudioOutputConfig {
    fn default() -> Self {
        Self {
            device_id: None,
            sample_rate: 48_000,
            volume: 1.0,
            codec_enabled: false,
            tagged: false,
            error_callback: None,
        }
    }
}

/// Configures and starts an output stream, which plays mono frames on every channel of a
/// device.
///
/// ```rust,no_run
/// use std::sync::mpsc;
/// use telepathy_audio::adapters::MpscSource;
/// use telepathy_audio::devices::CpalAudioHost;
/// use telepathy_audio::io::AudioOutputBuilder;
///
/// # fn main() -> Result<(), telepathy_audio::Error> {
/// let (frames, receiver) = mpsc::channel();
/// let output = AudioOutputBuilder::new()
///     .source(MpscSource::new(receiver))
///     .build(&CpalAudioHost::new())?;
///
/// // 10 ms of silence at 48 kHz.
/// let _ = frames.send(telepathy_audio::Bytes::from_static(&[0; 960]));
/// # Ok(())
/// # }
/// ```
pub struct AudioOutputBuilder<R>
where
    R: AudioDataSource,
{
    config: AudioOutputConfig,
    source: Option<R>,
    shared_output_volume: Option<Arc<AtomicF32>>,
    shared_deafened: Option<Arc<AtomicBool>>,
    shared_rms: Option<Arc<AtomicF32>>,
    shared_loss: Option<Arc<AtomicUsize>>,
    on_exit: Option<ProcessorExitCallback>,
}

impl AudioOutputBuilder<Box<dyn AudioDataSource>> {
    /// Starts from the default device and raw frames at 48 kHz.
    pub fn new() -> Self {
        Self {
            config: AudioOutputConfig::default(),
            source: None,
            shared_output_volume: None,
            shared_deafened: None,
            shared_rms: None,
            shared_loss: None,
            on_exit: None,
        }
    }
}

impl<R> AudioOutputBuilder<R>
where
    R: AudioDataSource,
{
    /// Sets the source of the frames to play.
    pub fn source<T: AudioDataSource>(self, source: T) -> AudioOutputBuilder<T> {
        AudioOutputBuilder {
            config: self.config,
            source: Some(source),
            shared_output_volume: self.shared_output_volume,
            shared_deafened: self.shared_deafened,
            shared_rms: self.shared_rms,
            shared_loss: self.shared_loss,
            on_exit: self.on_exit,
        }
    }

    /// Selects a device by its [`AudioDeviceInfo::id`](crate::devices::AudioDeviceInfo::id).
    /// `None` selects the default output device.
    pub fn device(mut self, device_id: Option<String>) -> Self {
        self.config.device_id = device_id;
        self
    }

    /// Sets the sample rate of the source in Hz. The default is 48 kHz.
    pub fn sample_rate(mut self, rate: u32) -> Self {
        self.config.sample_rate = rate;
        self
    }

    /// Sets the volume as a linear gain. The default is 1.0.
    pub fn volume(mut self, volume: f32) -> Self {
        self.config.volume = volume;
        self
    }

    /// Reads the volume from this atomic while the stream runs, and ignores
    /// [`volume`](Self::volume).
    pub fn output_volume_shared(mut self, volume: &Arc<AtomicF32>) -> Self {
        self.shared_output_volume = Some(volume.clone());
        self
    }

    /// Reads the deafened state from this atomic while the stream runs.
    pub fn deafened_shared(mut self, deafened: &Arc<AtomicBool>) -> Self {
        self.shared_deafened = Some(deafened.clone());
        self
    }

    /// Keeps the highest RMS level in this atomic until the reader resets it. The
    /// level is for samples from -1.0 to 1.0.
    pub fn rms_shared(mut self, rms: &Arc<AtomicF32>) -> Self {
        self.shared_rms = Some(rms.clone());
        self
    }

    /// Adds the number of dropped samples to this atomic. Samples are dropped
    /// when a frame is malformed or the device has no room.
    pub fn loss_shared(mut self, loss: &Arc<AtomicUsize>) -> Self {
        self.shared_loss = Some(loss.clone());
        self
    }

    /// Decodes the frames. This needs a source of frames that
    /// [`AudioInputBuilder::codec`](crate::io::AudioInputBuilder::codec) encoded.
    pub fn codec(mut self, enabled: bool) -> Self {
        self.config.codec_enabled = enabled;
        self
    }

    /// Plays frames from [`AudioInputBuilder::live`](crate::io::AudioInputBuilder::live).
    /// The first byte selects little-endian PCM (0) or SEA (1), overriding the fixed codec setting.
    pub fn tagged(mut self) -> Self {
        self.config.tagged = true;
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
    /// source closes. It ends without an error only when the source closes.
    pub fn on_exit<F>(mut self, callback: F) -> Self
    where
        F: FnOnce(Result<ProcessorEnd, Error>) + Send + 'static,
    {
        self.on_exit = Some(Box::new(callback));
        self
    }

    /// Opens the output device and starts playback. This needs a
    /// [`source`](Self::source).
    pub fn build<I>(
        mut self,
        host: &impl AudioHost<OutputStream = I>,
    ) -> Result<AudioOutputHandle<I>, Error>
    where
        I: Send + 'static,
    {
        if self.source.is_none() {
            return Err(Error::Config(ConfigError::MissingDataSource));
        }

        let error_callback = self.config.error_callback.take();
        let (processor_output, output_rate, stream) =
            host.open_output(self.config.device_id.as_deref(), error_callback)?;

        let output_volume = self
            .shared_output_volume
            .clone()
            .unwrap_or_else(|| Arc::new(AtomicF32::new(self.config.volume)));
        let deafened = self.shared_deafened.clone().unwrap_or_default();
        let rms_sender = self.shared_rms.clone().unwrap_or_default();
        let loss_sender = self.shared_loss.clone().unwrap_or_default();
        let source = self
            .source
            .ok_or(Error::Config(ConfigError::MissingDataSource))?;

        let state = OutputProcessorState::new(&output_volume, rms_sender, &deafened, loss_sender);

        let sea_header = SeaFileHeader {
            version: 1,
            channels: 1,
            chunk_size: NETWORK_FRAME as u16,
            frames_per_chunk: FRAME_SIZE as u16,
            sample_rate: self.config.sample_rate,
        };
        let decoder = if self.config.tagged {
            DecodeFrames::Tagged(SeaDecoder::new_tagged(sea_header)?)
        } else if self.config.codec_enabled {
            DecodeFrames::Sea(SeaDecoder::new(sea_header)?)
        } else {
            DecodeFrames::Pcm
        };

        let source_rate = self.config.sample_rate as usize;
        let processor_handle =
            thread::spawn_processor("output", source, self.on_exit, move |source| {
                process_output(
                    source,
                    processor_output,
                    source_rate,
                    output_rate as usize,
                    state,
                    decoder,
                )
            })?;

        Ok(AudioOutputHandle {
            _stream: Some(stream),
            _processor_handle: Some(processor_handle),
        })
    }
}

impl Default for AudioOutputBuilder<Box<dyn AudioDataSource>> {
    fn default() -> Self {
        Self::new()
    }
}

/// A running output stream. Dropping it closes the stream, but the processor
/// thread ends only once the source closes.
pub struct AudioOutputHandle<S> {
    _stream: Option<S>,
    _processor_handle: Option<JoinHandle<()>>,
}
