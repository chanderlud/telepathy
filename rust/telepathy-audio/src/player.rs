//! Playback of WAV and SEA files.
//!
//! ```rust,no_run
//! use telepathy_audio::player::AudioPlayer;
//!
//! async fn play_sound() {
//!     let player = AudioPlayer::new(-6.0);
//!     let bytes = std::fs::read("sound.wav").unwrap();
//!     let handle = player.play(bytes).await.unwrap();
//!     handle.cancel();
//! }
//! ```

use crate::devices::CpalAudioHost;
use crate::devices::DeviceDirection;
use crate::devices::DeviceError;
use crate::error::{
    AudioFileError, ChannelError, Error, StreamDirection, StreamError, TaskError,
    is_stream_diagnostic,
};
use crate::format::AudioFormat;
use crate::internal::processing::multiply;
#[cfg(target_family = "wasm")]
use crate::internal::thread::safe_spawn;
use crate::internal::traits::ring_frames;
use crate::internal::utils::{finite_gain, resampler_factory};
use crate::sea::codec::file::SeaFileHeader;
use crate::sea::decoder::SeaDecoder;
use crate::sea::encoder::{EncoderSettings, SeaEncoder};
use atomic_float::AtomicF32;
use audioadapter_buffers::direct::InterleavedSlice;
use bytes::BytesMut;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{DeviceId, Host, SampleFormat};
use nnnoiseless::FRAME_SIZE;
use rtrb::RingBuffer;
use rubato::{FixedSync, Resampler};
use std::ops::Range;
use std::sync::Arc;
#[cfg(not(target_family = "wasm"))]
use std::sync::Condvar;
#[cfg(not(target_family = "wasm"))]
use std::sync::Mutex as SyncMutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;
#[cfg(not(target_family = "wasm"))]
use std::time::Instant;
use tokio::select;
use tokio::sync::oneshot;
use tokio::sync::{Mutex, Notify};
use tracing::{debug, error, info, warn};
#[cfg(target_family = "wasm")]
use wasm_bindgen_futures::spawn_local;
#[cfg(target_family = "wasm")]
use wasm_sync::{Condvar, Mutex as SyncMutex};
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

/// One minute of mono audio at 48 kHz, which bounds the memory a SEA file decodes
/// to.
const MAX_DECODED_SEA_FRAMES: usize = 60 * 48_000 / FRAME_SIZE;
/// Frames in the fade that hides the click when playback is canceled.
const FADE_FRAMES: usize = 60;

/// How long the writer waits before it looks at the ring again on its own.
const WRITE_WAIT_BOUND: Duration = Duration::from_millis(50);

/// The interleaved samples of a file.
trait AudioFrameSource {
    /// Fills `output` and returns the number of frames per channel, or `None` at
    /// the end.
    fn next_frame(&mut self, output: &mut [f32]) -> Result<Option<usize>, Error>;

    /// Total number of sample frames per channel in the source.
    fn total_frame_count(&self) -> usize;

    fn format(&self) -> AudioFormat;
}

impl<T: AudioFrameSource + ?Sized> AudioFrameSource for Box<T> {
    fn next_frame(&mut self, output: &mut [f32]) -> Result<Option<usize>, Error> {
        (**self).next_frame(output)
    }

    fn total_frame_count(&self) -> usize {
        (**self).total_frame_count()
    }

    fn format(&self) -> AudioFormat {
        (**self).format()
    }
}

/// Scales samples of each WAV format to the range of the target type.
trait SampleConversion: Sized {
    fn from_u8_sample(value: u8) -> Self;
    fn from_i16_sample(value: i16) -> Self;
    fn from_i32_sample(value: i32) -> Self;
    fn from_f32_sample(value: f32) -> Self;
    fn from_f64_sample(value: f64) -> Self;
}

impl SampleConversion for i16 {
    fn from_u8_sample(value: u8) -> Self {
        ((value as i16) - 128) << 8
    }

    fn from_i16_sample(value: i16) -> Self {
        value
    }

    fn from_i32_sample(value: i32) -> Self {
        (value >> 16) as i16
    }

    fn from_f32_sample(value: f32) -> Self {
        (value * i16::MAX as f32).clamp(i16::MIN as f32, i16::MAX as f32) as i16
    }

    fn from_f64_sample(value: f64) -> Self {
        Self::from_f32_sample(value as f32)
    }
}

impl SampleConversion for f32 {
    fn from_u8_sample(value: u8) -> Self {
        (value as f32 / u8::MAX as f32) * 2.0 - 1.0
    }

    fn from_i16_sample(value: i16) -> Self {
        value as f32 / i16::MAX as f32
    }

    fn from_i32_sample(value: i32) -> Self {
        value as f32 / i32::MAX as f32
    }

    fn from_f32_sample(value: f32) -> Self {
        value
    }

    fn from_f64_sample(value: f64) -> Self {
        value as f32
    }
}

struct WavFrameSource {
    bytes: Vec<u8>,
    header: AudioHeader,
    position: usize, // Current byte offset in the data section
}

impl WavFrameSource {
    fn new(bytes: Vec<u8>, header: AudioHeader) -> Self {
        Self {
            bytes,
            header,
            position: 0,
        }
    }
}

impl AudioFrameSource for WavFrameSource {
    fn next_frame(&mut self, output: &mut [f32]) -> Result<Option<usize>, Error> {
        let data = &self.bytes[self.header.data.clone()];
        if self.position >= data.len() {
            return Ok(None);
        }

        // Only whole frames, so that every chunk starts at the first channel.
        let channels = self.format().channels();
        let samples_per_chunk = FRAME_SIZE / channels * channels;
        let chunk_size = samples_per_chunk * self.header.sample_format.sample_size();
        let chunk_end = (self.position + chunk_size).min(data.len());
        let chunk = &data[self.position..chunk_end];

        self.position = chunk_end;

        let frame_count =
            unpack_wav_frame::<f32>(chunk, self.header.sample_format, channels, output)?;
        if frame_count == 0 {
            Ok(None)
        } else {
            Ok(Some(frame_count))
        }
    }

    fn total_frame_count(&self) -> usize {
        self.header.data.len() / self.header.sample_format.sample_size() / self.format().channels()
    }

    fn format(&self) -> AudioFormat {
        self.header.format
    }
}

struct DecodedFrameSource {
    samples: Vec<[i16; FRAME_SIZE]>,
    format: AudioFormat,
    position: usize, // Current frame index
}

impl DecodedFrameSource {
    fn new(samples: Vec<[i16; FRAME_SIZE]>, format: AudioFormat) -> Self {
        Self {
            samples,
            format,
            position: 0,
        }
    }
}

impl AudioFrameSource for DecodedFrameSource {
    fn next_frame(&mut self, output: &mut [f32]) -> Result<Option<usize>, Error> {
        if self.position >= self.samples.len() {
            return Ok(None);
        }

        let samples_frame = &self.samples[self.position];
        self.position += 1;

        let scale = 1_f32 / i16::MAX as f32;
        for (sample, output) in samples_frame.iter().zip(output.iter_mut()) {
            *output = (*sample as f32) * scale;
        }

        Ok(Some(FRAME_SIZE / self.format.channels()))
    }

    fn total_frame_count(&self) -> usize {
        self.samples.len() * FRAME_SIZE / self.format.channels()
    }

    fn format(&self) -> AudioFormat {
        self.format
    }
}

/// Audio file header information parsed from WAV format.
struct AudioHeader {
    format: AudioFormat,
    sample_format: SampleFormat,
    /// Where the samples are in the file.
    data: Range<usize>,
}

impl TryFrom<&[u8]> for AudioHeader {
    type Error = Error;

    /// Reads the format and finds the samples in a whole WAV file.
    fn try_from(value: &[u8]) -> Result<Self, Self::Error> {
        if value.len() < 44 {
            return Err(Error::AudioFile(AudioFileError::TooShort {
                actual: value.len(),
                required: 44,
            }));
        }

        if &value[0..4] != b"RIFF" || &value[8..12] != b"WAVE" {
            return Err(Error::AudioFile(AudioFileError::InvalidSignature));
        }

        let mut format = None;
        let mut chunk_start: usize = 12;
        while let Some(chunk_header) = value.get(chunk_start..chunk_start.saturating_add(8)) {
            let (id, size) = chunk_header.split_at(4);
            let size = u32::from_le_bytes([size[0], size[1], size[2], size[3]]) as usize;
            let body_start = chunk_start + 8;
            let body_end = body_start.saturating_add(size);
            let body = &value[body_start..body_end.min(value.len())];
            match id {
                b"fmt " => format = Some(read_wav_format(body)?),
                b"data" => {
                    let (format, sample_format) =
                        format.ok_or(Error::AudioFile(AudioFileError::MissingChunk {
                            id: "fmt ",
                        }))?;
                    // A writer that cannot seek leaves the length at zero or at its
                    // maximum. Like ffmpeg, take the rest of the file for samples.
                    let data_end = if size == 0 {
                        value.len()
                    } else {
                        body_start + body.len()
                    };
                    return Ok(Self {
                        format,
                        sample_format,
                        data: body_start..data_end,
                    });
                }
                _ => {}
            }
            // Chunks start at even offsets.
            chunk_start = body_end.saturating_add(size % 2);
        }
        Err(Error::AudioFile(AudioFileError::MissingChunk {
            id: "data",
        }))
    }
}

/// Plays WAV and SEA files.
pub struct AudioPlayer {
    output_volume: Arc<AtomicF32>,
    output_device: Arc<Mutex<Option<DeviceId>>>,
    host: CpalAudioHost,
}

impl AudioPlayer {
    /// The volume is in decibels, and 0 leaves the samples unchanged. So does a volume that
    /// is not finite.
    pub fn new(output_volume_db: f32) -> Self {
        Self {
            output_volume: Arc::new(AtomicF32::new(finite_gain(output_volume_db).unwrap_or(1.0))),
            output_device: Default::default(),
            host: CpalAudioHost::new(),
        }
    }

    /// Plays a WAV or SEA file with up to 8 channels at 8 to 192 kHz.
    ///
    /// Returns once playback has started, or an error if the file or the output
    /// device cannot be used.
    pub async fn play(&self, bytes: Vec<u8>) -> Result<SoundHandle, Error> {
        // Parse the whole file first, so a file that cannot be played is
        // reported here instead of after the output stream has started.
        let source = spawn_cpu_task(move || open_frame_source(bytes)).await?;

        let output_device = get_output_device(&self.output_device, self.host.inner()).await?;
        let output_config = output_device.default_output_config().map_err(|source| {
            Error::Device(DeviceError::DefaultConfig {
                direction: DeviceDirection::Output,
                source,
            })
        })?;

        let cancel = Arc::new(Notify::new());
        let cancel_clone = cancel.clone();
        let output_volume = self.output_volume.clone();

        let (init_tx, init_rx) = oneshot::channel::<Result<(), Error>>();

        #[cfg(not(target_family = "wasm"))]
        tokio::spawn(async move {
            if let Err(e) = play_sound_with_device(
                source,
                cancel_clone,
                output_device,
                output_config,
                output_volume,
                init_tx,
            )
            .await
            {
                // The caller already got any initialization error through
                // `init_tx`.
                debug!("Playback error (after init): {:?}", e);
            }
        });

        #[cfg(target_family = "wasm")]
        spawn_local(async move {
            if let Err(e) = play_sound_with_device(
                source,
                cancel_clone,
                output_device,
                output_config,
                output_volume,
                init_tx,
            )
            .await
            {
                debug!("Playback error (after init): {:?}", e);
            }
        });

        match init_rx.await {
            Ok(Ok(())) => Ok(SoundHandle { cancel }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(Error::Task(TaskError::PlaybackInitChannelClosed)),
        }
    }

    /// Sets the volume in decibels for sounds that start later. A volume that is not finite
    /// changes nothing.
    pub fn set_volume(&self, volume_db: f32) {
        match finite_gain(volume_db) {
            Some(gain) => self.output_volume.store(gain, Relaxed),
            None => warn!(volume_db, "player_volume_refused"),
        }
    }

    /// `None` selects the default device.
    pub async fn set_output_device(&self, device_id: Option<DeviceId>) {
        *self.output_device.lock().await = device_id;
    }

    pub fn host(&self) -> Arc<Host> {
        self.host.clone_inner()
    }
}

/// Controls a playing sound, which goes on when the handle is dropped.
pub struct SoundHandle {
    cancel: Arc<Notify>,
}

impl SoundHandle {
    /// Fades the sound out and ends it.
    pub fn cancel(&self) {
        self.cancel.notify_one();
    }
}

/// Writes to a ring that the stream callback drains, and waits for room instead
/// of dropping samples.
struct BlockingRingBufferOutput {
    producer: rtrb::Producer<f32>,
    notify: Arc<Condvar>,
    /// Holds no data. The condvar needs a mutex to wait on.
    mutex: SyncMutex<()>,
    /// Ends the wait for room, because a canceled stream stops draining the ring.
    canceled: Arc<AtomicBool>,
}

impl BlockingRingBufferOutput {
    fn new(producer: rtrb::Producer<f32>, notify: Arc<Condvar>, canceled: Arc<AtomicBool>) -> Self {
        Self {
            producer,
            notify,
            mutex: SyncMutex::new(()),
            canceled,
        }
    }

    /// Returns an error when playback is canceled or the stream is gone.
    fn write_samples_blocking(&mut self, samples: &[f32]) -> Result<(), Error> {
        let target = samples.len();
        loop {
            if self.canceled.load(Relaxed) {
                return Err(Error::Channel(ChannelError::BlockingWriteCanceled));
            }

            if self.producer.slots() >= target {
                break;
            }

            if self.producer.is_abandoned() {
                return Err(Error::Channel(ChannelError::ConsumerAbandoned));
            }

            let guard = self.mutex.lock().unwrap();

            if self.canceled.load(Relaxed) {
                drop(guard);
                return Err(Error::Channel(ChannelError::BlockingWriteCanceled));
            }

            if self.producer.slots() >= target {
                drop(guard);
                break;
            }

            // The callback notifies without the mutex, so a wakeup can be missed.
            drop(self.notify.wait_timeout(guard, WRITE_WAIT_BOUND).unwrap());
        }

        let chunk = self.producer.write_chunk_uninit(target)?;
        chunk.fill_from_iter(samples.iter().copied());
        Ok(())
    }
}

/// Reaches zero on the last faded frame, so that the silence after it starts
/// without a click.
fn fade_gain(frame: usize) -> f32 {
    (1_f32 - (frame + 1) as f32 / FADE_FRAMES as f32).max(0_f32)
}

/// Reads the body of a `fmt ` chunk.
fn read_wav_format(body: &[u8]) -> Result<(AudioFormat, SampleFormat), Error> {
    /// The format code is in the first bytes of the subformat instead. Writers use this
    /// for more than two channels.
    const EXTENSIBLE: u16 = 0xFFFE;

    if body.len() < 16 {
        return Err(Error::AudioFile(AudioFileError::MissingChunk {
            id: "fmt ",
        }));
    }

    let audio_format = match (u16::from_le_bytes([body[0], body[1]]), body.get(24..26)) {
        (EXTENSIBLE, Some(subformat)) => u16::from_le_bytes([subformat[0], subformat[1]]),
        (audio_format, _) => audio_format,
    };
    let channels = u16::from_le_bytes([body[2], body[3]]);
    let sample_rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
    let bits_per_sample = u16::from_le_bytes([body[14], body[15]]);

    let sample_format = match (audio_format, bits_per_sample) {
        (1, 8) => SampleFormat::U8,
        (1, 16) => SampleFormat::I16,
        (1, 32) => SampleFormat::I32,
        (3, 32) => SampleFormat::F32,
        (3, 64) => SampleFormat::F64,
        _ => {
            return Err(Error::AudioFile(AudioFileError::UnsupportedSampleFormat {
                audio_format,
                bits_per_sample,
            }));
        }
    };
    let format = AudioFormat::new(channels, sample_rate).map_err(Error::AudioFile)?;
    Ok((format, sample_format))
}

/// Encodes a WAV file as SEA, with all channels averaged into one.
pub async fn wav_to_sea(bytes: Vec<u8>, residual_bits: f32) -> Result<Vec<u8>, Error> {
    let spec = AudioHeader::try_from(&bytes[..])?;
    let channels = spec.format.channels();
    let sample_rate = spec.format.sample_rate();

    let sample_size = match spec.sample_format {
        SampleFormat::U8 => 1,
        SampleFormat::I16 => 2,
        SampleFormat::I32 | SampleFormat::F32 => 4,
        SampleFormat::F64 => 8,
        _ => 1,
    };

    let sample_format = spec.sample_format;

    spawn_cpu_task(move || {
        let settings = EncoderSettings {
            frames_per_chunk: FRAME_SIZE as u16,
            vbr: true,
            residual_bits,
            ..Default::default()
        };

        let mut encoder = SeaEncoder::new(1, sample_rate, settings)?;

        let mut samples = [0_i16; FRAME_SIZE];
        let mut buffer = BytesMut::new();
        let mut data: Vec<u8> = SeaFileHeader {
            version: 1,
            channels: 1,
            chunk_size: 0,
            frames_per_chunk: FRAME_SIZE as u16,
            sample_rate,
        }
        .serialize()
        .to_vec();

        let mut buf: Vec<i16> = vec![0; FRAME_SIZE * channels];

        for chunk in bytes[spec.data].chunks(FRAME_SIZE * sample_size * channels) {
            let frames = unpack_wav_frame(chunk, sample_format, channels, &mut buf)?;

            downmix_interleaved_to_mono(&buf, channels, FRAME_SIZE.min(frames), &mut samples);

            if frames < FRAME_SIZE {
                for sample in samples.iter_mut().take(FRAME_SIZE).skip(frames) {
                    *sample = 0;
                }
            }

            encoder.encode_frame(samples, &mut buffer)?;
            data.extend_from_slice(buffer.as_ref());
        }

        // update the header with the real chunk size
        data[6..=7].copy_from_slice(encoder.chunk_size().to_le_bytes().as_ref());
        Ok::<Vec<u8>, Error>(data)
    })
    .await
}

/// Decodes a SEA file in full, so call this from a blocking context.
fn open_frame_source(bytes: Vec<u8>) -> Result<Box<dyn AudioFrameSource + Send>, Error> {
    let source: Box<dyn AudioFrameSource + Send> = if bytes.starts_with(b"RIFF") {
        let header = AudioHeader::try_from(&bytes[..])?;
        Box::new(WavFrameSource::new(bytes, header))
    } else {
        Box::new(decode_sea(&bytes)?)
    };

    if source.total_frame_count() == 0 {
        return Err(Error::AudioFile(AudioFileError::NoAudio));
    }
    Ok(source)
}

/// Decodes a whole SEA file the way the player does, to refuse one that would not play.
pub fn check_sea_file(bytes: &[u8]) -> Result<(), Error> {
    if decode_sea(bytes)?.total_frame_count() == 0 {
        return Err(Error::AudioFile(AudioFileError::NoAudio));
    }
    Ok(())
}

fn decode_sea(bytes: &[u8]) -> Result<DecodedFrameSource, Error> {
    let started = Instant::now();
    let codec_error = |error| Error::AudioFile(AudioFileError::Codec(error));

    let header = SeaFileHeader::from_frame(bytes).map_err(codec_error)?;
    info!("loaded header {:?}", header);
    let format = header.audio_format().map_err(codec_error)?;
    let chunks = bytes[14..].chunks(header.chunk_size as usize);
    validate_sea_frame_count(chunks.len())?;

    let mut decoder = SeaDecoder::new(header).map_err(codec_error)?;
    let mut decoded = Vec::with_capacity(chunks.len());
    let mut buffer = [0_i16; FRAME_SIZE];
    for chunk in chunks {
        decoder
            .decode_frame(chunk, &mut buffer)
            .map_err(codec_error)?;
        decoded.push(buffer);
    }
    info!("decoding sound took {:?}", started.elapsed());

    Ok(DecodedFrameSource::new(decoded, format))
}

/// Falls back to the default device when the configured one is gone.
async fn get_output_device(
    output_device: &Arc<Mutex<Option<DeviceId>>>,
    host: &Host,
) -> Result<cpal::Device, Error> {
    if let Some(ref id) = *output_device.lock().await
        && let Some(device) = host.device_by_id(id)
    {
        return Ok(device);
    }

    host.default_output_device()
        .ok_or(Error::Device(DeviceError::NoOutputDevice))
}

/// Reports through `init_tx` whether playback started, then returns when it has
/// ended.
async fn play_sound_with_device(
    source: Box<dyn AudioFrameSource + Send>,
    cancel: Arc<Notify>,
    output_device: cpal::Device,
    output_config: cpal::SupportedStreamConfig,
    output_volume: Arc<AtomicF32>,
    init_tx: oneshot::Sender<Result<(), Error>>,
) -> Result<(), Error> {
    let init_result: Result<_, Error> = async {
        let output_rate = output_config.sample_rate() as usize;

        let processor_canceled = Arc::new(AtomicBool::new(false));
        let processor_finished = Arc::new(AtomicBool::new(false));

        let output_channels = output_config.channels() as usize;
        let (processor_producer, stream_consumer) =
            RingBuffer::<f32>::new(ring_frames(output_config.sample_rate()) * output_channels);
        let space_available = Arc::new(Condvar::new());
        let processor_output = BlockingRingBufferOutput::new(
            processor_producer,
            space_available.clone(),
            processor_canceled.clone(),
        );

        let output_finished = Arc::new(Notify::new());
        let output_finished_clone = output_finished.clone();
        let mut last_samples = vec![0_f32; output_channels];
        // A counter used for fading out the last samples when the sound is canceled
        let mut i = 0;

        let processor_canceled_for_stream = processor_canceled.clone();
        let processor_finished_for_stream = processor_finished.clone();
        let space_available_for_stream = space_available.clone();

        let processor_canceled_on_error = processor_canceled.clone();
        let output_finished_on_error = output_finished.clone();
        let space_available_on_error = space_available.clone();

        let mut stream_consumer = stream_consumer;
        #[cfg(target_os = "ios")]
        let session_change = crate::devices::lock_session_change();
        let output_stream = output_device
            .build_output_stream(
                output_config.into(),
                move |output: &mut [f32], _| {
                    let mut canceled = processor_canceled_for_stream.load(Relaxed);
                    let mut made_space = false;
                    for frame in output.chunks_mut(output_channels) {
                        if canceled {
                            if i == FADE_FRAMES {
                                frame.fill(0_f32);
                                continue;
                            }

                            let gain = fade_gain(i);
                            for (out, sample) in frame.iter_mut().zip(&last_samples) {
                                *out = sample * gain;
                            }
                            i += 1;
                            if i == FADE_FRAMES {
                                output_finished_clone.notify_one();
                            }
                        } else {
                            match stream_consumer.read_chunk(output_channels) {
                                Ok(chunk) => {
                                    for (sample, out) in chunk.into_iter().zip(frame.iter_mut()) {
                                        *out = sample;
                                    }
                                    last_samples.copy_from_slice(frame);
                                    made_space = true;
                                }
                                Err(_) => {
                                    // If the processor has finished and the buffer is empty, begin fading out.
                                    // If the processor is still running, hold the last samples (prevents pops).
                                    if processor_finished_for_stream.load(Relaxed) {
                                        processor_canceled_for_stream.store(true, Relaxed);
                                        canceled = true;
                                    }
                                    frame.copy_from_slice(&last_samples);
                                }
                            }
                        }
                    }
                    // Waking the writer is a system call, so once per callback is enough.
                    if made_space {
                        space_available_for_stream.notify_one();
                    }
                },
                move |err| {
                    if is_stream_diagnostic(&err) {
                        warn!(error = %err, "player_stream_diagnostic");
                        return;
                    }
                    error!("Error in player stream: {}", err);
                    // The device may never run the callback above again, so the fade
                    // cannot be what ends the sound.
                    processor_canceled_on_error.store(true, Relaxed);
                    space_available_on_error.notify_one();
                    output_finished_on_error.notify_one();
                },
                None,
            )
            .map_err(|source| {
                Error::Stream(StreamError::BuildOutputStream {
                    config: Some(output_config),
                    source,
                })
            })?;

        let processor_canceled_for_processor = processor_canceled.clone();
        let processor_finished_for_processor = processor_finished.clone();

        let processor_future = spawn_cpu_task(move || {
            let result = processor(
                source,
                output_volume,
                processor_output,
                output_channels,
                output_rate,
                processor_canceled_for_processor,
            );
            processor_finished_for_processor.store(true, Relaxed);
            result
        });

        output_stream.play().map_err(|source| {
            Error::Stream(StreamError::Play {
                direction: StreamDirection::Output,
                source,
            })
        })?;
        #[cfg(target_os = "ios")]
        drop(session_change);

        Ok((
            output_stream,
            output_finished,
            processor_canceled,
            processor_future,
            space_available,
        ))
    }
    .await;

    let (output_stream, output_finished, processor_canceled, processor_future, space_available) =
        match init_result {
            Ok(state) => {
                let _ = init_tx.send(Ok(()));
                state
            }
            Err(e) => {
                let _ = init_tx.send(Err(e));
                return Err(Error::Task(TaskError::PlaybackInitChannelClosed));
            }
        };

    tokio::pin!(processor_future);

    let mut processor_join: Option<_> = None;

    select! {
        _ = cancel.notified() => {
            debug!("reached cancel sound branch");
            // Starts the fade and wakes the processor if it is waiting for room.
            processor_canceled.store(true, Relaxed);
            space_available.notify_one();
        }
        result = &mut processor_future => {
            debug!("processor finished: {:?}", result);
            processor_join = Some(result);
        }
    }

    output_finished.notified().await;
    // The device may still have the end of the fade in its buffer.
    cfg_if::cfg_if! {
        if #[cfg(target_family = "wasm")] {
            wasmtimer::tokio::sleep(Duration::from_secs(1)).await;
        } else {
             tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    drop(output_stream);
    debug!("starting to tear down player stack");
    match processor_join {
        Some(result) => result?,
        None => processor_future.await?,
    };
    debug!("finished tearing down player stack");
    Ok(())
}

fn downmix_interleaved_to_mono(
    input: &[i16],
    channels: usize,
    frame_count: usize,
    output: &mut [i16],
) {
    debug_assert!(channels > 0);

    for (frame_idx, output_item) in output.iter_mut().enumerate().take(frame_count) {
        let frame_offset = frame_idx * channels;
        let mut sum = 0_i32;
        for channel in 0..channels {
            sum += input[frame_offset + channel] as i32;
        }
        *output_item = (sum / channels as i32) as i16;
    }
}

fn processor<S: AudioFrameSource>(
    mut source: S,
    output_volume: Arc<AtomicF32>,
    mut output: BlockingRingBufferOutput,
    output_channels: usize,
    output_rate: usize,
    processor_canceled: Arc<AtomicBool>,
) -> Result<(), Error> {
    let format = source.format();
    let channels_usize = format.channels();
    let input_rate = format.sample_rate() as usize;

    // The length, the position and the fades all count frames of the output.
    let audio_len = (source.total_frame_count() as u64 * output_rate as u64)
        .div_ceil(input_rate as u64) as usize;
    let mut position = 0;

    let fade_basis = audio_len as f64 / 100_f64;
    let fade_out = fade_basis;
    let fade_in = audio_len as f64 - fade_basis;

    let mut resampler = resampler_factory(
        input_rate,
        output_rate,
        channels_usize,
        FRAME_SIZE / channels_usize,
        FixedSync::Input,
    )?;
    let output_size = resampler
        .as_ref()
        .map(|r| r.output_frames_max() * channels_usize)
        .unwrap_or(FRAME_SIZE);

    // The resampler puts silence before the sound, which is not played.
    let mut delay = resampler.as_ref().map_or(0, |r| r.output_delay());

    // The input for the resampler
    let mut pre_buf = vec![0_f32; FRAME_SIZE];
    // The output for the resampler
    let mut post_buf = vec![0_f32; output_size];
    let mut out_buf = Vec::with_capacity(output_channels);

    let output_volume = output_volume.load(Relaxed);

    loop {
        if processor_canceled.load(Relaxed) {
            break;
        }

        let actual_frame_count = match source.next_frame(&mut pre_buf)? {
            Some(frame_count) => frame_count,
            // The resampler still holds the end of the sound.
            None if resampler.is_some() && position < audio_len => {
                pre_buf.fill(0_f32);
                0
            }
            None => break,
        };

        multiply(&mut pre_buf, output_volume);

        let (target_buffer, len) = if let Some(resampler) = &mut resampler {
            let input_adapter =
                InterleavedSlice::new(&pre_buf, channels_usize, FRAME_SIZE / channels_usize)?;
            let mut output_adapter = InterleavedSlice::new_mut(
                &mut post_buf,
                channels_usize,
                output_size / channels_usize,
            )?;
            let processed =
                resampler.process_into_buffer(&input_adapter, &mut output_adapter, None)?;
            (&mut post_buf, processed.1)
        } else {
            (&mut pre_buf, actual_frame_count)
        };

        let skipped = delay.min(len);
        delay -= skipped;
        // The last block of the resampler goes on after the end of the sound.
        let end = len.min(skipped + audio_len - position);
        for i in skipped..end {
            if processor_canceled.load(Relaxed) {
                break;
            }

            let delta = (audio_len - position) as f64;
            let multiplier = if delta < fade_out {
                delta / fade_basis
            } else if delta > fade_in {
                position as f64 / fade_basis
            } else {
                1_f64
            };

            position += 1;

            for j in 0..output_channels {
                // This handles when there are more output channels than input channels
                let src_ch = if j >= channels_usize { 0 } else { j };
                let sample = target_buffer[i * channels_usize + src_ch];
                out_buf.push(sample * multiplier as f32);
            }

            output.write_samples_blocking(&out_buf)?;
            out_buf.clear();
        }
    }

    Ok(())
}

/// Unpacks whole frames, zeroes the rest of `output` and returns the number of
/// frames.
fn unpack_wav_frame<T: SampleConversion + Clone>(
    chunk: &[u8],
    sample_format: SampleFormat,
    channels: usize,
    output: &mut [T],
) -> Result<usize, Error> {
    let bytes_per_sample = sample_format.sample_size();
    let bytes_per_frame = bytes_per_sample * channels;

    output.fill(T::from_f32_sample(0.0));

    let mut frame_count = 0;

    for (frame, output) in chunk
        .chunks(bytes_per_frame)
        .zip(output.chunks_mut(channels))
    {
        if frame.len() < bytes_per_frame {
            break;
        }

        for (ch_idx, sample_bytes) in frame.chunks(bytes_per_sample).enumerate() {
            if ch_idx >= output.len() {
                break;
            }

            let sample = match sample_format {
                SampleFormat::U8 => T::from_u8_sample(sample_bytes[0]),
                SampleFormat::I16 => {
                    let value = i16::from_le_bytes(sample_bytes.try_into().map_err(|_| {
                        Error::AudioFile(AudioFileError::InvalidSampleBytes {
                            sample_format,
                            bytes_per_sample,
                            actual: sample_bytes.len(),
                        })
                    })?);
                    T::from_i16_sample(value)
                }
                SampleFormat::I32 => {
                    let value = i32::from_le_bytes(sample_bytes.try_into().map_err(|_| {
                        Error::AudioFile(AudioFileError::InvalidSampleBytes {
                            sample_format,
                            bytes_per_sample,
                            actual: sample_bytes.len(),
                        })
                    })?);
                    T::from_i32_sample(value)
                }
                SampleFormat::F32 => {
                    let value = f32::from_le_bytes(sample_bytes.try_into().map_err(|_| {
                        Error::AudioFile(AudioFileError::InvalidSampleBytes {
                            sample_format,
                            bytes_per_sample,
                            actual: sample_bytes.len(),
                        })
                    })?);
                    T::from_f32_sample(value)
                }
                SampleFormat::F64 => {
                    let value = f64::from_le_bytes(sample_bytes.try_into().map_err(|_| {
                        Error::AudioFile(AudioFileError::InvalidSampleBytes {
                            sample_format,
                            bytes_per_sample,
                            actual: sample_bytes.len(),
                        })
                    })?);
                    T::from_f64_sample(value)
                }
                _ => {
                    return Err(Error::AudioFile(AudioFileError::UnknownSampleFormat(
                        sample_format,
                    )));
                }
            };

            output[ch_idx] = sample;
        }

        frame_count += 1;
    }

    Ok(frame_count)
}

/// Runs `f` off the async thread. The web has no blocking pool, so `f` gets its
/// own thread there.
#[cfg(not(target_family = "wasm"))]
async fn spawn_cpu_task<F, R>(f: F) -> Result<R, Error>
where
    F: FnOnce() -> Result<R, Error> + Send + 'static,
    R: Send + 'static,
{
    tokio::task::spawn_blocking(f).await.map_err(Error::from)?
}

#[cfg(target_family = "wasm")]
async fn spawn_cpu_task<F, R>(f: F) -> Result<R, Error>
where
    F: FnOnce() -> Result<R, Error> + Send + 'static,
    R: Send + 'static,
{
    let (tx, rx) = oneshot::channel();
    safe_spawn(move || {
        let result = f();
        let _ = tx.send(result);
    })?;
    rx.await?
}

fn validate_sea_frame_count(frame_count: usize) -> Result<(), Error> {
    if frame_count > MAX_DECODED_SEA_FRAMES {
        return Err(Error::AudioFile(AudioFileError::TooLarge {
            actual: frame_count,
            limit: MAX_DECODED_SEA_FRAMES,
        }));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(target_family = "wasm"))]
    use crate::devices::scripted_device::{Failure, ScriptedDevice};
    use crate::internal::utils::db_to_multiplier;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    struct TestFrameSource {
        format: AudioFormat,
        total_frames: usize,
        data: Vec<f32>,
        yielded: bool,
    }

    impl AudioFrameSource for TestFrameSource {
        fn next_frame(&mut self, output: &mut [f32]) -> Result<Option<usize>, Error> {
            if self.yielded {
                return Ok(None);
            }

            output.fill(0.0);
            output[..self.data.len()].copy_from_slice(&self.data);
            self.yielded = true;
            Ok(Some(self.total_frames))
        }

        fn total_frame_count(&self) -> usize {
            self.total_frames
        }

        fn format(&self) -> AudioFormat {
            self.format
        }
    }

    fn assert_samples_close(actual: &[f32], expected: &[f32]) {
        assert_eq!(actual.len(), expected.len());
        for (idx, (actual, expected)) in actual.iter().zip(expected.iter()).enumerate() {
            assert!(
                (actual - expected).abs() < 1e-4,
                "sample {idx} mismatch: expected {expected}, got {actual}"
            );
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn scripted_player(device: &ScriptedDevice) -> AudioPlayer {
        AudioPlayer {
            output_volume: Arc::new(AtomicF32::new(1.0)),
            output_device: Default::default(),
            host: CpalAudioHost::from(device.host()),
        }
    }

    #[cfg(not(target_family = "wasm"))]
    async fn wait_until(mut condition: impl FnMut() -> bool) -> bool {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !condition() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .is_ok()
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn a_sound_plays_on_the_selected_device_or_else_on_the_default() {
        let selected: DeviceId = "custom:scripted".parse().unwrap();
        let gone: DeviceId = "custom:unplugged".parse().unwrap();
        let sound = make_i16_wav(1, 48_000, &[16_000; 480]);
        for (has_default, device_id, plays) in [
            (false, Some(selected), true),
            (false, Some(gone.clone()), false),
            (false, None, false),
            (true, Some(gone), true),
            (true, None, true),
        ] {
            let device = ScriptedDevice::new(2, 48_000, SampleFormat::F32);
            let mut player = scripted_player(&device);
            if !has_default {
                player.host = CpalAudioHost::from(device.host_without_default());
            }
            player.set_output_device(device_id.clone()).await;
            assert!(Arc::ptr_eq(&player.host(), &player.host.clone_inner()));

            let started = player.play(sound.clone()).await;

            assert_eq!(
                device.is_open(),
                plays,
                "{device_id:?}, default: {has_default}"
            );
            match started {
                Ok(handle) => {
                    // Lets the playback task end before the runtime does.
                    handle.cancel();
                    device.report(cpal::ErrorKind::DeviceNotAvailable);
                }
                Err(error) => assert!(
                    matches!(error, Error::Device(DeviceError::NoOutputDevice)),
                    "{error}"
                ),
            }
        }
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn a_device_that_refuses_a_sound_is_closed_and_the_caller_hears_why() {
        let device = ScriptedDevice::new(2, 48_000, SampleFormat::F32);
        let player = scripted_player(&device);
        let sound = make_i16_wav(1, 48_000, &[16_000; 96_000]);
        for refused in [
            Failure::ReadConfig,
            Failure::Build,
            Failure::Start,
            Failure::Crash,
        ] {
            device.set_failure(Some(refused));
            let error = player.play(sound.clone()).await.err().unwrap();
            let named = match &error {
                Error::Device(DeviceError::DefaultConfig {
                    direction: DeviceDirection::Output,
                    ..
                }) => Failure::ReadConfig,
                Error::Stream(StreamError::BuildOutputStream {
                    config: Some(config),
                    ..
                }) if config.sample_rate() == 48_000 => Failure::Build,
                Error::Stream(StreamError::Play {
                    direction: StreamDirection::Output,
                    ..
                }) => Failure::Start,
                Error::Task(TaskError::PlaybackInitChannelClosed) => Failure::Crash,
                other => panic!("{refused:?}: {other:?}"),
            };
            assert_eq!(named, refused);
            assert_eq!(
                error.to_string().ends_with("used by another app"),
                refused != Failure::Crash,
                "{error}"
            );
            assert!(!device.is_open(), "{refused:?}");
        }

        device.set_failure(None);
        let handle = player.play(sound).await.unwrap();
        assert!(wait_until(|| device.play::<f32>(480)[959] > 0.4).await);
        handle.cancel();
        device.report(cpal::ErrorKind::DeviceNotAvailable);
    }

    /// The app can close during a sound. Its runtime then waits for the thread that reads the
    /// sound, which itself waits for a device that is closed.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_runtime_can_end_during_a_sound() {
        let device = ScriptedDevice::new(2, 48_000, SampleFormat::F32);
        let sound = make_i16_wav(1, 48_000, &[16_000; 96_000]);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            scripted_player(&device).play(sound).await.unwrap();
            assert!(wait_until(|| device.play::<f32>(480)[959] > 0.4).await);
        });

        let (ended, runtime_end) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(runtime);
            ended.send(()).unwrap();
        });

        assert!(runtime_end.recv_timeout(Duration::from_secs(10)).is_ok());
        assert!(!device.is_open());
    }

    /// A device that is gone never runs the callback again, so nothing else can end
    /// the fade or make room in the ring.
    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn a_lost_device_ends_the_sound_and_closes_its_stream() {
        for cancel_first in [false, true] {
            let device = ScriptedDevice::new(2, 48_000, SampleFormat::F32);
            let sound = make_i16_wav(1, 48_000, &[16_000; 96_000]);
            let handle = scripted_player(&device).play(sound).await.unwrap();
            assert!(wait_until(|| device.play::<f32>(480)[959] > 0.4).await);

            if cancel_first {
                handle.cancel();
            }
            device.report(cpal::ErrorKind::DeviceNotAvailable);
            let closed = wait_until(|| !device.is_open()).await;
            // Otherwise a writer that still waits for room keeps the runtime alive.
            handle.cancel();

            assert!(
                closed,
                "the stream of a lost device stays open, canceled first: {cancel_first}"
            );
        }
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn a_report_from_a_running_device_keeps_the_sound_playing() {
        let device = ScriptedDevice::new(2, 48_000, SampleFormat::F32);
        let sound = make_i16_wav(1, 48_000, &[16_000; 96_000]);
        let handle = scripted_player(&device).play(sound).await.unwrap();
        assert!(wait_until(|| device.play::<f32>(480)[959] > 0.4).await);

        for kind in [
            cpal::ErrorKind::Xrun,
            cpal::ErrorKind::RealtimeDenied,
            cpal::ErrorKind::DeviceChanged,
        ] {
            device.report(kind);
            // Longer than the cancel fade.
            assert!(
                device.play::<f32>(480)[959] > 0.4,
                "{kind:?} ended the sound"
            );
        }

        handle.cancel();
        assert!(wait_until(|| device.play::<f32>(480)[959] == 0.0).await);
        assert!(wait_until(|| !device.is_open()).await);
    }
    /// Reads frames one at a time until the first one at full level, so what follows is
    /// steady.
    #[cfg(not(target_family = "wasm"))]
    async fn play_until(device: &ScriptedDevice, level: f32) {
        let reached =
            wait_until(|| (0..480).any(|_| (device.play::<f32>(1)[0] - level).abs() < 1e-3));
        assert!(reached.await, "the sound never reached {level}");
    }

    /// The fade of audio-3 as the device gets it, over 60 frames whatever the callback
    /// size is.
    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn a_canceled_sound_ramps_down_from_its_last_frame_to_silence() {
        for callback_frames in [1, 7, 480] {
            let device = ScriptedDevice::new(2, 48_000, SampleFormat::F32);
            // Left and right differ, so a fade that mixes them up shows.
            let samples = [16_384, -8_192].repeat(96_000);
            let sound = make_i16_wav(2, 48_000, &samples);
            let handle = scripted_player(&device).play(sound).await.unwrap();
            play_until(&device, 0.5).await;

            handle.cancel();
            let mut faded = Vec::new();
            let silent = wait_until(|| {
                faded.extend(device.play::<f32>(callback_frames));
                faded.ends_with(&[0.0, 0.0])
            });
            assert!(silent.await);

            let frames = faded.as_chunks::<2>().0;
            let start = frames.iter().position(|frame| frame[0] < 0.4999).unwrap();
            for (step, frame) in frames[start..].iter().enumerate() {
                let gain = (1.0 - (step + 1) as f32 / 60.0).max(0.0);
                assert!(
                    (frame[0] - 0.5 * gain).abs() < 1e-3 && (frame[1] + 0.25 * gain).abs() < 1e-3,
                    "step {step} in callbacks of {callback_frames}: {frame:?}, gain {gain}"
                );
            }
            assert!(wait_until(|| !device.is_open()).await);
        }
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn a_sound_keeps_the_volume_it_started_with_and_ends_by_itself() {
        const FRAMES: usize = 24_000;
        let device = ScriptedDevice::new(3, 48_000, SampleFormat::F32);
        let player = scripted_player(&device);
        player.set_volume(-20.0);
        for refused in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            player.set_volume(refused);
        }
        let sound = make_i16_wav(2, 48_000, &[16_384, -8_192].repeat(FRAMES));
        let _handle = player.play(sound).await.unwrap();

        let mut played: Vec<[f32; 3]> = Vec::new();
        let ended = wait_until(|| {
            if device.is_open() {
                played.extend(device.play::<f32>(480).as_chunks::<3>().0);
            }
            if played.last().is_some_and(|frame| frame[0] > 0.0) {
                player.set_volume(0.0);
            }
            !device.is_open()
        });
        assert!(
            ended.await,
            "the stream stays open after the end of the sound"
        );

        // A third output channel repeats the first one.
        let steady = [0.05, -0.025, 0.05];
        let is_steady = |frame: &&[f32; 3]| {
            frame
                .iter()
                .zip(steady)
                .all(|(sample, level)| (sample - level).abs() < 1e-4)
        };
        // The first and last hundredth of a sound fade. A frame repeats while the ring is
        // empty, so only the steps between frames are known.
        let fade = FRAMES / 100;
        let steady_frames = played.iter().filter(is_steady).count();
        assert!(
            steady_frames >= FRAMES - 2 * fade,
            "{steady_frames} frames at full level"
        );
        let largest_step = played
            .windows(2)
            .map(|pair| (pair[1][0] - pair[0][0]).abs())
            .fold(0.0, f32::max);
        assert!(
            largest_step <= 1.01 * steady[0] / fade as f32,
            "a step of {largest_step} clicks"
        );
        assert_eq!(played.last().unwrap(), &[0.0; 3]);
    }

    /// See audio-3 in docs/findings/2026-12-18-network-race-audit/audio.md.
    #[test]
    fn cancel_fade_ramps_monotonically_to_silence_within_fade_frames() {
        let gains: Vec<f32> = (0..FADE_FRAMES).map(fade_gain).collect();
        assert!(gains[0] < 1.0 && gains[0] > 0.9, "first gain {}", gains[0]);
        assert!(
            gains.windows(2).all(|pair| pair[1] < pair[0]),
            "the fade must decrease every frame: {gains:?}"
        );
        assert_eq!(
            gains[FADE_FRAMES - 1],
            0.0,
            "the last faded frame must be silent so the zero fill that follows is continuous"
        );
        let max_step = gains
            .windows(2)
            .map(|pair| pair[0] - pair[1])
            .fold(0_f32, f32::max);
        assert!(max_step <= 1.0 / FADE_FRAMES as f32 + f32::EPSILON);
    }

    #[test]
    fn sea_decode_rejects_frame_counts_above_memory_limit() {
        // One minute at 48 kHz.
        const LIMIT: usize = 6_000;
        assert!(validate_sea_frame_count(LIMIT).is_ok());
        assert!(matches!(
            validate_sea_frame_count(LIMIT + 1),
            Err(Error::AudioFile(AudioFileError::TooLarge { .. }))
        ));
    }

    fn make_wav_header(
        channels: u16,
        sample_rate: u32,
        audio_format: u16,
        bits_per_sample: u16,
    ) -> Vec<u8> {
        let mut header = vec![0u8; 44];
        let bytes_per_sample = bits_per_sample / 8;
        let block_align = channels.saturating_mul(bytes_per_sample);
        let byte_rate = sample_rate.saturating_mul(block_align as u32);

        header[0..4].copy_from_slice(b"RIFF");
        header[8..12].copy_from_slice(b"WAVE");
        header[12..16].copy_from_slice(b"fmt ");
        header[16..20].copy_from_slice(&16u32.to_le_bytes());
        header[20..22].copy_from_slice(&audio_format.to_le_bytes());
        header[22..24].copy_from_slice(&channels.to_le_bytes());
        header[24..28].copy_from_slice(&sample_rate.to_le_bytes());
        header[28..32].copy_from_slice(&byte_rate.to_le_bytes());
        header[32..34].copy_from_slice(&block_align.to_le_bytes());
        header[34..36].copy_from_slice(&bits_per_sample.to_le_bytes());
        header[36..40].copy_from_slice(b"data");
        header
    }

    fn make_i16_wav(channels: u16, sample_rate: u32, samples: &[i16]) -> Vec<u8> {
        let mut bytes = make_wav_header(channels, sample_rate, 1, 16);
        let data_len = (samples.len() * 2) as u32;
        let riff_len = 36 + data_len;
        bytes[4..8].copy_from_slice(&riff_len.to_le_bytes());
        bytes[40..44].copy_from_slice(&data_len.to_le_bytes());
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes
    }

    /// A SEA file holding `chunk_count` chunks of a quiet ramp.
    fn make_sea(channels: u8, sample_rate: u32, chunk_count: usize) -> Vec<u8> {
        let frames_per_chunk = (FRAME_SIZE / channels as usize) as u16;
        let settings = EncoderSettings {
            frames_per_chunk,
            scale_factor_frames: frames_per_chunk.min(20) as u8,
            ..Default::default()
        };
        let mut encoder = SeaEncoder::new(channels, sample_rate, settings).unwrap();
        let mut chunks = Vec::new();
        let mut chunk = BytesMut::new();
        for _ in 0..chunk_count {
            let samples = std::array::from_fn(|index| index as i16);
            encoder.encode_frame(samples, &mut chunk).unwrap();
            chunks.extend_from_slice(&chunk);
        }

        let mut file = SeaFileHeader {
            version: 1,
            channels,
            chunk_size: encoder.chunk_size(),
            frames_per_chunk,
            sample_rate,
        }
        .serialize()
        .to_vec();
        file.extend_from_slice(&chunks);
        file
    }

    fn assert_i16_close(actual: i16, expected: i16, tolerance: i16) {
        let diff = (actual as i32 - expected as i32).abs();
        assert!(
            diff <= tolerance as i32,
            "expected {expected}, got {actual}, diff {diff}"
        );
    }

    #[test]
    fn test_db_to_multiplier() {
        assert!((db_to_multiplier(0.0) - 1.0).abs() < 0.001);

        assert!((db_to_multiplier(-20.0) - 0.1).abs() < 0.001);

        assert!((db_to_multiplier(20.0) - 10.0).abs() < 0.001);
    }

    #[test]
    fn test_audio_header_parsing() {
        let header = make_wav_header(2, 44_100, 1, 16);

        let parsed = AudioHeader::try_from(&header[..]).unwrap();
        assert_eq!(parsed.format.channels(), 2);
        assert_eq!(parsed.format.sample_rate(), 44_100);
        assert!(matches!(parsed.sample_format, SampleFormat::I16));
    }

    #[test]
    fn test_audio_header_too_short() {
        let short_header = [0u8; 20];
        assert!(AudioHeader::try_from(&short_header[..]).is_err());
    }

    #[test]
    fn test_audio_header_rejects_invalid_wav_metadata() {
        let mut bad_riff = make_wav_header(1, 48_000, 1, 16);
        bad_riff[0..4].copy_from_slice(b"RIFX");

        let zero_channels = make_wav_header(0, 48_000, 1, 16);
        let zero_sample_rate = make_wav_header(1, 0, 1, 16);
        let unsupported_format = make_wav_header(1, 48_000, 2, 16);
        let unsupported_depth = make_wav_header(1, 48_000, 1, 24);

        assert!(matches!(
            AudioHeader::try_from(&bad_riff[..]),
            Err(Error::AudioFile(AudioFileError::InvalidSignature))
        ));
        assert!(matches!(
            AudioHeader::try_from(&zero_channels[..]),
            Err(Error::AudioFile(AudioFileError::ZeroChannels))
        ));
        assert!(matches!(
            AudioHeader::try_from(&zero_sample_rate[..]),
            Err(Error::AudioFile(AudioFileError::ZeroSampleRate))
        ));
        assert!(matches!(
            AudioHeader::try_from(&unsupported_format[..]),
            Err(Error::AudioFile(AudioFileError::UnsupportedSampleFormat {
                audio_format: 2,
                bits_per_sample: 16
            }))
        ));
        assert!(matches!(
            AudioHeader::try_from(&unsupported_depth[..]),
            Err(Error::AudioFile(AudioFileError::UnsupportedSampleFormat {
                audio_format: 1,
                bits_per_sample: 24
            }))
        ));
    }

    #[test]
    fn open_frame_source_accepts_supported_formats() {
        for sample_rate in [8_000, 44_100, 48_000, 96_000, 192_000] {
            for channels in [1_u8, 2, 8] {
                let samples = vec![1_000_i16; FRAME_SIZE];
                let wav = make_i16_wav(channels.into(), sample_rate, &samples);
                let sea = make_sea(channels, sample_rate, 1);

                for (kind, bytes) in [("WAV", wav), ("SEA", sea)] {
                    let source = open_frame_source(bytes).unwrap_or_else(|error| {
                        panic!("{kind} at {sample_rate} Hz with {channels} channels: {error}")
                    });
                    assert_eq!(
                        source.format(),
                        AudioFormat::new(channels.into(), sample_rate).unwrap()
                    );
                    assert_eq!(source.total_frame_count(), FRAME_SIZE / channels as usize);
                }
            }
        }
    }

    #[test]
    fn open_frame_source_rejects_unplayable_files() {
        let samples = vec![1_000_i16; FRAME_SIZE];
        let wav = make_i16_wav(1, 48_000, &samples);
        let sea = make_sea(1, 48_000, 2);

        let cases = [
            ("WAV at 1 Hz", make_i16_wav(1, 1, &samples)),
            ("WAV below the range", make_i16_wav(1, 7_999, &samples)),
            ("WAV above the range", make_i16_wav(1, 192_001, &samples)),
            (
                "WAV at the highest rate",
                make_i16_wav(1, u32::MAX, &samples),
            ),
            ("nine-channel WAV", make_i16_wav(9, 48_000, &samples)),
            ("480-channel WAV", make_i16_wav(480, 8_009, &samples)),
            ("SEA at 1 Hz", make_sea(1, 1, 1)),
            ("SEA above the range", make_sea(1, 192_001, 1)),
            ("SEA at the highest rate", make_sea(1, u32::MAX, 1)),
            ("twelve-channel SEA", make_sea(12, 48_000, 1)),
            ("240-channel SEA", make_sea(240, 8_009, 1)),
            ("empty file", Vec::new()),
            ("WAV cut inside the header", wav[..43].to_vec()),
            ("WAV cut after the header", wav[..44].to_vec()),
            ("WAV cut inside the first frame", wav[..45].to_vec()),
            ("SEA cut inside the header", sea[..13].to_vec()),
            ("SEA cut after the header", sea[..14].to_vec()),
            (
                "SEA cut inside the last chunk",
                sea[..sea.len() - 1].to_vec(),
            ),
        ];

        let accepted: Vec<&str> = cases
            .into_iter()
            .filter(|(_, bytes)| open_frame_source(bytes.clone()).is_ok())
            .map(|(name, _)| name)
            .collect();
        assert!(accepted.is_empty(), "accepted: {accepted:?}");
    }

    /// Seven channels do not divide the 480-sample buffer, so a chunk that ends
    /// inside a frame would shift every later sample to another channel.
    #[test]
    fn seven_channel_wav_keeps_channels_in_place() {
        const CHANNELS: usize = 7;
        const FRAMES: usize = 200;
        let samples: Vec<i16> = (0..FRAMES)
            .flat_map(|_| (1..=CHANNELS as i16).map(|channel| channel * 1_000))
            .collect();
        let mut source = open_frame_source(make_i16_wav(7, 48_000, &samples)).unwrap();

        let mut played = Vec::new();
        let mut buffer = vec![0_f32; FRAME_SIZE];
        while let Some(frames) = source.next_frame(&mut buffer).unwrap() {
            played.extend_from_slice(&buffer[..frames * CHANNELS]);
        }

        let expected: Vec<f32> = samples.iter().map(|&s| f32::from_i16_sample(s)).collect();
        assert_samples_close(&played, &expected);
    }

    #[test]
    fn test_sample_conversion_i16_from_u8() {
        assert_eq!(i16::from_u8_sample(128), 0);
        assert_eq!(i16::from_u8_sample(0), -32768);
        assert_eq!(i16::from_u8_sample(255), 32512);
    }

    #[test]
    fn test_sample_conversion_i16_from_i16() {
        assert_eq!(i16::from_i16_sample(0), 0);
        assert_eq!(i16::from_i16_sample(i16::MAX), i16::MAX);
        assert_eq!(i16::from_i16_sample(i16::MIN), i16::MIN);
    }

    #[test]
    fn test_sample_conversion_i16_from_i32() {
        assert_eq!(i16::from_i32_sample(i32::MAX), i16::MAX);
        assert_eq!(i16::from_i32_sample(i32::MIN), i16::MIN);
        assert_eq!(i16::from_i32_sample(0), 0);
    }

    #[test]
    fn test_sample_conversion_i16_from_f32() {
        assert_eq!(i16::from_f32_sample(1.0), i16::MAX);
        assert_eq!(i16::from_f32_sample(-1.0), -i16::MAX);
        assert_eq!(i16::from_f32_sample(0.0), 0);
        assert_eq!(i16::from_f32_sample(2.0), i16::MAX);
        assert_eq!(i16::from_f32_sample(-2.0), i16::MIN);
    }

    #[test]
    fn test_sample_conversion_f32_from_u8() {
        assert!((f32::from_u8_sample(0) - (-1.0)).abs() < 0.01);
        assert!((f32::from_u8_sample(255) - 1.0).abs() < 0.01);
        assert!(f32::from_u8_sample(128).abs() < 0.01);
    }

    #[test]
    fn test_sample_conversion_f32_from_i16() {
        assert!((f32::from_i16_sample(i16::MAX) - 1.0).abs() < 0.001);
        assert!(f32::from_i16_sample(i16::MIN) < -0.99);
        assert!((f32::from_i16_sample(0)).abs() < 0.001);
    }

    #[test]
    fn test_sample_conversion_f32_from_i32() {
        assert!((f32::from_i32_sample(i32::MAX) - 1.0).abs() < 0.001);
        assert!((f32::from_i32_sample(0)).abs() < 0.001);
    }

    #[test]
    fn test_sample_conversion_f32_from_f32() {
        assert_eq!(f32::from_f32_sample(0.5), 0.5);
        assert_eq!(f32::from_f32_sample(-0.5), -0.5);
        assert_eq!(f32::from_f32_sample(1.0), 1.0);
    }

    #[test]
    fn test_sample_conversion_f32_from_f64() {
        assert!((f32::from_f64_sample(0.5_f64) - 0.5).abs() < 0.001);
        assert!((f32::from_f64_sample(-0.5_f64) - (-0.5)).abs() < 0.001);
    }

    #[test]
    fn test_unpack_wav_frame_u8_mono() {
        let chunk = vec![64_u8, 128, 192];
        let mut output = vec![0.0_f32; 3];

        let frames = unpack_wav_frame(&chunk, SampleFormat::U8, 1, &mut output).unwrap();

        assert_eq!(frames, 3);
        assert_samples_close(&output, &[-0.4980392, 0.00392163, 0.5058824]);
    }

    #[test]
    fn test_unpack_wav_frame_u8_stereo() {
        let chunk = vec![64_u8, 192, 128, 255];
        let mut output = vec![0.0_f32; 4];

        let frames = unpack_wav_frame(&chunk, SampleFormat::U8, 2, &mut output).unwrap();

        assert_eq!(frames, 2);
        assert_samples_close(&output, &[-0.4980392, 0.5058824, 0.00392163, 1.0]);
    }

    #[test]
    fn test_unpack_wav_frame_i16_mono() {
        let mut chunk = Vec::new();
        chunk.extend_from_slice(&1000_i16.to_le_bytes());
        chunk.extend_from_slice(&(-1000_i16).to_le_bytes());

        let mut output = vec![0.0_f32; 2];
        let frames = unpack_wav_frame(&chunk, SampleFormat::I16, 1, &mut output).unwrap();

        assert_eq!(frames, 2);
        assert_samples_close(
            &output,
            &[1000.0 / i16::MAX as f32, -1000.0 / i16::MAX as f32],
        );
    }

    #[test]
    fn test_unpack_wav_frame_i16_stereo() {
        let mut chunk = Vec::new();
        chunk.extend_from_slice(&10000_i16.to_le_bytes()); // L1
        chunk.extend_from_slice(&(-10000_i16).to_le_bytes()); // R1
        chunk.extend_from_slice(&5000_i16.to_le_bytes()); // L2
        chunk.extend_from_slice(&(-5000_i16).to_le_bytes()); // R2

        let mut output = vec![0.0_f32; 4];
        let frames = unpack_wav_frame(&chunk, SampleFormat::I16, 2, &mut output).unwrap();

        assert_eq!(frames, 2);
        assert_samples_close(
            &output,
            &[
                10000.0 / i16::MAX as f32,
                -10000.0 / i16::MAX as f32,
                5000.0 / i16::MAX as f32,
                -5000.0 / i16::MAX as f32,
            ],
        );
    }

    #[test]
    fn test_unpack_wav_frame_i32_mono() {
        let mut chunk = Vec::new();
        chunk.extend_from_slice(&(i32::MAX / 2).to_le_bytes());

        let mut output = vec![0.0_f32; 1];
        let frames = unpack_wav_frame(&chunk, SampleFormat::I32, 1, &mut output).unwrap();

        assert_eq!(frames, 1);
        assert!((output[0] - 0.5).abs() < 0.01);
    }

    #[test]
    fn test_unpack_wav_frame_f32_stereo() {
        let mut chunk = Vec::new();
        chunk.extend_from_slice(&0.75_f32.to_le_bytes()); // L1
        chunk.extend_from_slice(&(-0.25_f32).to_le_bytes()); // R1

        let mut output = vec![0.0_f32; 2];
        let frames = unpack_wav_frame(&chunk, SampleFormat::F32, 2, &mut output).unwrap();

        assert_eq!(frames, 1);
        assert!((output[0] - 0.75).abs() < 0.001);
        assert!((output[1] - (-0.25)).abs() < 0.001);
    }

    #[test]
    fn test_unpack_wav_frame_f64_mono() {
        let mut chunk = Vec::new();
        chunk.extend_from_slice(&0.333_f64.to_le_bytes());

        let mut output = vec![0.0_f32; 1];
        let frames = unpack_wav_frame(&chunk, SampleFormat::F64, 1, &mut output).unwrap();

        assert_eq!(frames, 1);
        assert!((output[0] - 0.333).abs() < 0.001);
    }
    /// Each sample type at zero, near its ends and, for floats, past them.
    #[test]
    fn every_wav_sample_type_converts_to_the_range_of_the_target() {
        fn unpack<T: SampleConversion + Clone>(format: SampleFormat, bytes: &[u8]) -> Vec<T> {
            let count = bytes.len() / format.sample_size();
            let mut output = vec![T::from_f32_sample(1.0); count];
            assert_eq!(
                unpack_wav_frame(bytes, format, 1, &mut output).unwrap(),
                count
            );
            output
        }
        let f32_bytes = [0.0, 1.0, -1.0, 0.5, 2.0, -2.0, f32::NAN].map(f32::to_le_bytes);
        let f64_bytes = [0.0, 1.0, -1.0, 0.5, 2.0, -2.0, f64::NAN].map(f64::to_le_bytes);
        let i32_bytes = [0, i32::MAX, i32::MIN, 1 << 30, 65_535, -1].map(i32::to_le_bytes);
        let i16_bytes = [0, i16::MAX, i16::MIN, 1 << 14].map(i16::to_le_bytes);

        for (format, bytes, expected) in [
            (
                SampleFormat::U8,
                &[128, 255, 0, 192][..],
                &[0, 32_512, -32_768, 16_384][..],
            ),
            (
                SampleFormat::I16,
                i16_bytes.as_flattened(),
                &[0, 32_767, -32_768, 16_384],
            ),
            (
                SampleFormat::I32,
                i32_bytes.as_flattened(),
                &[0, 32_767, -32_768, 16_384, 0, -1],
            ),
            (
                SampleFormat::F32,
                f32_bytes.as_flattened(),
                &[0, 32_767, -32_767, 16_383, 32_767, -32_768, 0],
            ),
            (
                SampleFormat::F64,
                f64_bytes.as_flattened(),
                &[0, 32_767, -32_767, 16_383, 32_767, -32_768, 0],
            ),
        ] {
            assert_eq!(unpack::<i16>(format, bytes), expected, "{format} to i16");
        }
        for (format, bytes, expected) in [
            (
                SampleFormat::U8,
                &[128, 255, 0, 192][..],
                &[0.0, 1.0, -1.0, 0.5][..],
            ),
            (
                SampleFormat::I16,
                i16_bytes.as_flattened(),
                &[0.0, 1.0, -1.0, 0.5],
            ),
            (
                SampleFormat::I32,
                i32_bytes.as_flattened(),
                &[0.0, 1.0, -1.0, 0.5, 0.0, 0.0],
            ),
            // The volume step limits floats and silences NaN.
            (
                SampleFormat::F32,
                &f32_bytes.as_flattened()[..24],
                &[0.0, 1.0, -1.0, 0.5, 2.0, -2.0],
            ),
            (
                SampleFormat::F64,
                &f64_bytes.as_flattened()[..48],
                &[0.0, 1.0, -1.0, 0.5, 2.0, -2.0],
            ),
        ] {
            let converted = unpack::<f32>(format, bytes);
            assert_eq!(converted.len(), expected.len());
            for (converted, expected) in converted.iter().zip(expected) {
                // Half a step of the 8-bit format.
                let close = (converted - expected).abs() <= 1.0 / 128.0;
                assert!(close, "{format} to f32: {converted}, not {expected}");
            }
        }
    }

    #[test]
    fn test_unpack_wav_frame_surround_51() {
        // 5.1 surround (6 channels) with I16 samples
        let channels = 6;
        let mut chunk = Vec::new();
        for i in 0..channels {
            chunk.extend_from_slice(&((i as i16 + 1) * 1000).to_le_bytes());
        }

        let mut output = vec![0.0_f32; channels];
        let frames = unpack_wav_frame(&chunk, SampleFormat::I16, channels, &mut output).unwrap();

        assert_eq!(frames, 1);
        for (i, sample) in output.iter().enumerate() {
            let expected = (i as i16 + 1) * 1000;
            let expected_f32 = expected as f32 / i16::MAX as f32;
            assert!((*sample - expected_f32).abs() < 0.001);
        }
    }

    #[test]
    fn test_unpack_wav_frame_empty_chunk() {
        let chunk: Vec<u8> = Vec::new();
        let mut output = vec![1.0_f32, 1.0];

        let frames = unpack_wav_frame(&chunk, SampleFormat::I16, 2, &mut output).unwrap();

        assert_eq!(frames, 0);
        assert_eq!(output, vec![0.0, 0.0]);
    }

    #[test]
    fn test_unpack_wav_frame_partial_frame() {
        // Stereo I16 requires 4 bytes per frame, provide only 3
        let chunk = vec![0_u8, 0, 0];

        let mut output = vec![1.0_f32, 1.0];
        let frames = unpack_wav_frame(&chunk, SampleFormat::I16, 2, &mut output).unwrap();

        assert_eq!(frames, 0);
        assert_eq!(output, vec![0.0, 0.0]);
    }

    #[test]
    fn test_unpack_wav_frame_to_i16() {
        let mut chunk = Vec::new();
        chunk.extend_from_slice(&i16::MAX.to_le_bytes()); // L1
        chunk.extend_from_slice(&i16::MIN.to_le_bytes()); // R1

        let mut output = vec![0_i16; 2];
        let frames = unpack_wav_frame(&chunk, SampleFormat::I16, 2, &mut output).unwrap();

        assert_eq!(frames, 1);
        assert_eq!(output, vec![i16::MAX, i16::MIN]);
    }

    #[test]
    fn test_unpack_wav_frame_u8_to_i16() {
        let chunk = vec![0_u8, 128, 255]; // Min, center, max

        let mut output = vec![0_i16; 3];
        let frames = unpack_wav_frame(&chunk, SampleFormat::U8, 1, &mut output).unwrap();

        assert_eq!(frames, 3);
        assert_eq!(output[0], -32768);
        assert_eq!(output[1], 0);
        assert_eq!(output[2], 32512);
    }

    #[test]
    fn test_unpack_wav_frame_f32_to_i16() {
        let mut chunk = Vec::new();
        chunk.extend_from_slice(&1.0_f32.to_le_bytes());
        chunk.extend_from_slice(&0.0_f32.to_le_bytes());
        chunk.extend_from_slice(&(-1.0_f32).to_le_bytes());

        let mut output = vec![0_i16; 3];
        let frames = unpack_wav_frame(&chunk, SampleFormat::F32, 1, &mut output).unwrap();

        assert_eq!(frames, 3);
        assert_eq!(output[0], i16::MAX);
        assert_eq!(output[1], 0);
        assert_eq!(output[2], -i16::MAX);
    }

    #[test]
    fn test_wav_frame_source_next_frame_and_eos() {
        // 2 frames, stereo I16: [L1, R1, L2, R2]
        let bytes = make_i16_wav(2, 48_000, &[1000, -1000, 2000, -2000]);
        let header = AudioHeader::try_from(&bytes[..]).unwrap();
        let mut src = WavFrameSource::new(bytes, header);
        let mut out = vec![0.0_f32; FRAME_SIZE];

        assert_eq!(src.format().channels(), 2);
        assert_eq!(src.total_frame_count(), 2);

        let frames = src.next_frame(&mut out).unwrap().unwrap();
        assert_eq!(frames, 2);
        assert_samples_close(
            &out[..4],
            &[
                1000.0 / i16::MAX as f32,
                -1000.0 / i16::MAX as f32,
                2000.0 / i16::MAX as f32,
                -2000.0 / i16::MAX as f32,
            ],
        );

        let next = src.next_frame(&mut out).unwrap();
        assert!(next.is_none());
    }

    fn riff_chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut chunk = id.to_vec();
        chunk.extend_from_slice(&(body.len() as u32).to_le_bytes());
        chunk.extend_from_slice(body);
        if body.len() % 2 == 1 {
            chunk.push(0);
        }
        chunk
    }

    fn riff_file(chunks: &[Vec<u8>]) -> Vec<u8> {
        let mut bytes = b"RIFF\0\0\0\0WAVE".to_vec();
        bytes.extend(chunks.iter().flatten());
        let riff_len = bytes.len() as u32 - 8;
        bytes[4..8].copy_from_slice(&riff_len.to_le_bytes());
        bytes
    }

    /// Common encoders write other chunks around the samples, and a longer `fmt `
    /// chunk with a `fact` chunk for float samples.
    #[tokio::test]
    async fn wav_samples_are_read_from_the_data_chunk_only() {
        fn played(bytes: Vec<u8>) -> Vec<f32> {
            let mut source = open_frame_source(bytes).unwrap();
            let mut samples = Vec::new();
            let mut frame = [0_f32; FRAME_SIZE];
            while let Some(frames) = source.next_frame(&mut frame).unwrap() {
                samples.extend_from_slice(&frame[..frames]);
            }
            assert_eq!(source.total_frame_count(), samples.len());
            samples
        }

        let tone = |index: usize| (index as f32 * 0.06).sin() * 0.5;
        let int_data: Vec<u8> = (0..1_000)
            .flat_map(|index| ((tone(index) * 32_767.0) as i16).to_le_bytes())
            .collect();
        let float_data: Vec<u8> = (0..1_000)
            .flat_map(|index| tone(index).to_le_bytes())
            .collect();
        let list = riff_chunk(b"LIST", b"INFOISFT\x0e\0\0\0Lavf61.7.100\0\0");

        for (audio_format, bits, data) in [(1, 16, int_data), (3, 32, float_data)] {
            let header = make_wav_header(1, 48_000, audio_format, bits);
            let format = riff_chunk(b"fmt ", &header[20..36]);
            let long_format = riff_chunk(b"fmt ", &[&header[20..36], &[0, 0]].concat());
            let samples = riff_chunk(b"data", &data);
            let with_length = |length: u32| {
                let mut samples = samples.clone();
                samples[4..8].copy_from_slice(&length.to_le_bytes());
                samples
            };
            // The subformat is the format code and the rest of a fixed GUID.
            let mut extensible = [&0xFFFE_u16.to_le_bytes(), &header[22..36]].concat();
            extensible.extend_from_slice(&[22, 0, bits as u8, 0, 4, 0, 0, 0]);
            extensible.extend_from_slice(&audio_format.to_le_bytes());
            extensible.extend([0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71]);
            let extensible = riff_chunk(b"fmt ", &extensible);

            let plain = riff_file(&[format.clone(), samples.clone()]);
            let expected = played(plain.clone());
            assert_eq!(expected.len(), 1_000);
            assert!((expected[26] - tone(26)).abs() < 1e-4);
            let expected_sea = wav_to_sea(plain, 5.0).await.unwrap();

            for (name, chunks) in [
                (
                    "a list before",
                    vec![format.clone(), list.clone(), samples.clone()],
                ),
                (
                    "a list after",
                    vec![format.clone(), samples.clone(), list.clone()],
                ),
                (
                    "an odd chunk before",
                    vec![
                        format.clone(),
                        riff_chunk(b"JUNK", &[7; 33]),
                        samples.clone(),
                    ],
                ),
                (
                    "a chunk before the format",
                    vec![
                        riff_chunk(b"JUNK", &[7; 28]),
                        format.clone(),
                        samples.clone(),
                    ],
                ),
                (
                    "a long format and a fact",
                    vec![
                        long_format,
                        riff_chunk(b"fact", &1_000_u32.to_le_bytes()),
                        samples.clone(),
                    ],
                ),
                (
                    "an unknown length",
                    vec![format.clone(), with_length(u32::MAX)],
                ),
                ("no length", vec![format.clone(), with_length(0)]),
                ("an extensible format", vec![extensible, samples.clone()]),
            ] {
                let file = riff_file(&chunks);
                assert!(
                    played(file.clone()) == expected,
                    "{bits} bits, {name}: played"
                );
                assert!(
                    wav_to_sea(file, 5.0).await.unwrap() == expected_sea,
                    "{bits} bits, {name}: converted"
                );
            }
        }
    }
    #[test]
    fn a_wav_that_ends_inside_a_sample_plays_the_samples_before_it() {
        let mut wav = make_i16_wav(1, 48_000, &[16_384; FRAME_SIZE]);
        wav.push(0x40);
        wav[40..44].copy_from_slice(&(2 * FRAME_SIZE as u32 + 1).to_le_bytes());
        let mut source = open_frame_source(wav).unwrap();
        let mut frame = [0.0; FRAME_SIZE];

        assert_eq!(source.total_frame_count(), FRAME_SIZE);
        assert_eq!(source.next_frame(&mut frame).unwrap(), Some(FRAME_SIZE));
        assert_eq!(source.next_frame(&mut frame).unwrap(), None);
    }

    /// Two chunks and a part of a third. The rest of the last chunk must be silent, not what
    /// the chunk before left behind.
    #[tokio::test]
    async fn a_converted_wav_holds_the_mean_of_its_channels_for_every_format() {
        const FRAMES: usize = 1_100;
        let left = |index: usize| (index as f64 * 0.06).sin() * 0.5;
        let right = |index: usize| (index as f64 * 0.06).sin() * 0.1;
        let samples = || (0..FRAMES).flat_map(|index| [left(index), right(index)]);
        let i16_data: Vec<u8> = samples()
            .flat_map(|sample| ((sample * 32_767.0) as i16).to_le_bytes())
            .collect();
        let i32_data: Vec<u8> = samples()
            .flat_map(|sample| ((sample * 2_147_483_647.0) as i32).to_le_bytes())
            .collect();

        for (audio_format, bits, data) in [
            (
                1,
                8,
                samples()
                    .map(|sample| (sample * 127.0 + 128.0) as u8)
                    .collect(),
            ),
            (1, 16, i16_data),
            (1, 32, i32_data),
            (
                3,
                32,
                samples()
                    .flat_map(|sample| (sample as f32).to_le_bytes())
                    .collect(),
            ),
            (3, 64, samples().flat_map(f64::to_le_bytes).collect()),
        ] {
            let header = make_wav_header(2, 48_000, audio_format, bits);
            let format = riff_chunk(b"fmt ", &header[20..36]);
            let wav = riff_file(&[format, riff_chunk(b"data", &data)]);

            let sea = wav_to_sea(wav, 8.0).await.unwrap();

            assert_eq!(sea[14], 2, "the chunks have a variable bit rate");
            let mut source = open_frame_source(sea).unwrap();
            assert_eq!(source.total_frame_count(), 3 * FRAME_SIZE);
            let mut converted = Vec::new();
            let mut frame = [0.0; FRAME_SIZE];
            while source.next_frame(&mut frame).unwrap().is_some() {
                converted.extend_from_slice(&frame);
            }
            for (index, &sample) in converted.iter().enumerate() {
                let expected = if index < FRAMES {
                    ((left(index) + right(index)) / 2.0) as f32
                } else {
                    0.0
                };
                assert!(
                    (sample - expected).abs() < 0.02,
                    "format {audio_format} with {bits} bits, sample {index}: {sample}, not {expected}"
                );
            }
        }
    }

    #[test]
    fn a_sea_file_is_checked_as_a_whole() {
        let file = make_sea(1, 48_000, 3);
        assert!(check_sea_file(&file).is_ok());
        assert!(matches!(
            check_sea_file(&file[..14]),
            Err(Error::AudioFile(AudioFileError::NoAudio))
        ));
        assert!(matches!(
            check_sea_file(&file[..file.len() - 1]),
            Err(Error::AudioFile(AudioFileError::Codec(_)))
        ));
    }

    #[tokio::test]
    async fn wav_files_without_a_usable_chunk_are_rejected() {
        let header = make_wav_header(1, 48_000, 1, 16);
        let format = riff_chunk(b"fmt ", &header[20..36]);
        let samples = riff_chunk(b"data", &[1; 960]);
        let mut endless = riff_chunk(b"JUNK", &[7; 32]);
        endless[4..8].copy_from_slice(&u32::MAX.to_le_bytes());

        for (name, chunks) in [
            (
                "no samples",
                vec![format.clone(), riff_chunk(b"JUNK", &[7; 32])],
            ),
            ("no format", vec![samples.clone()]),
            (
                "the format after the samples",
                vec![samples.clone(), format.clone()],
            ),
            (
                "a short format",
                vec![riff_chunk(b"fmt ", &header[20..34]), samples.clone()],
            ),
            (
                "an extensible format without a subformat",
                vec![
                    riff_chunk(b"fmt ", &[&[0xFE, 0xFF], &header[22..36]].concat()),
                    samples.clone(),
                ],
            ),
            ("a chunk past the end", vec![format, endless, samples]),
        ] {
            let file = riff_file(&chunks);
            assert!(open_frame_source(file.clone()).is_err(), "{name}: played");
            assert!(wav_to_sea(file, 5.0).await.is_err(), "{name}: converted");
        }
    }

    #[test]
    fn test_decoded_frame_source_next_frame_and_eos() {
        let mut frame = [0_i16; FRAME_SIZE];
        for (i, sample) in frame.iter_mut().enumerate() {
            *sample = if i % 2 == 0 { i as i16 } else { -(i as i16) };
        }

        let mut src = DecodedFrameSource::new(vec![frame], AudioFormat::new(2, 48_000).unwrap());
        let mut out = vec![0.0_f32; FRAME_SIZE];

        assert_eq!(src.format().channels(), 2);
        assert_eq!(src.total_frame_count(), FRAME_SIZE / 2);

        let frames = src.next_frame(&mut out).unwrap().unwrap();
        assert_eq!(frames, FRAME_SIZE / 2);

        let scale = 1_f32 / i16::MAX as f32;
        assert!(out[0].abs() < 1e-6);
        assert!((out[1] + scale).abs() < 1e-6);
        assert!((out[2] - (2_f32 * scale)).abs() < 1e-6);
        assert!((out[3] - (-3_f32 * scale)).abs() < 1e-6);

        let next = src.next_frame(&mut out).unwrap();
        assert!(next.is_none());
    }

    #[test]
    fn test_processor_preserves_interleaved_stereo_frames() {
        let source = TestFrameSource {
            format: AudioFormat::new(2, 48_000).unwrap(),
            total_frames: 4,
            data: vec![0.1, 0.9, 0.2, 0.8, 0.3, 0.7, 0.4, 0.6],
            yielded: false,
        };
        let (producer, mut consumer) = RingBuffer::<f32>::new(32);
        let canceled = Arc::new(AtomicBool::new(false));
        let output =
            BlockingRingBufferOutput::new(producer, Arc::new(Condvar::new()), canceled.clone());

        processor(
            source,
            Arc::new(AtomicF32::new(1.0)),
            output,
            2,
            48_000,
            canceled,
        )
        .unwrap();

        let samples: Vec<f32> = consumer.read_chunk(8).unwrap().into_iter().collect();
        let expected_frames = [[0.0, 0.0], [0.2, 0.8], [0.3, 0.7], [0.4, 0.6]];

        for (frame, expected) in samples.chunks_exact(2).zip(expected_frames.iter()) {
            assert_samples_close(frame, expected);
        }
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn processor_plays_every_channel_at_the_rate_limits() {
        const CHANNELS: usize = 8;
        const OUTPUT_RATE: usize = 48_000;
        const FRAMES: usize = 1_200;

        for input_rate in [8_000, 192_000] {
            let samples: Vec<i16> = (0..FRAMES)
                .flat_map(|_| (1..=CHANNELS as i16).map(|channel| channel * 1_000))
                .collect();
            let source = open_frame_source(make_i16_wav(8, input_rate, &samples)).unwrap();
            let (producer, mut consumer) = RingBuffer::<f32>::new(128 * 1024);
            let canceled = Arc::new(AtomicBool::new(false));
            let output =
                BlockingRingBufferOutput::new(producer, Arc::new(Condvar::new()), canceled.clone());

            processor(
                source,
                Arc::new(AtomicF32::new(1.0)),
                output,
                CHANNELS,
                OUTPUT_RATE,
                canceled,
            )
            .unwrap();

            let played: Vec<f32> = consumer
                .read_chunk(consumer.slots())
                .unwrap()
                .into_iter()
                .collect();
            let expected_frames = FRAMES * OUTPUT_RATE / input_rate as usize;
            let played_frames = played.len() / CHANNELS;
            assert!(
                played_frames.abs_diff(expected_frames) <= expected_frames / 10,
                "{input_rate} Hz played {played_frames} frames, expected about {expected_frames}"
            );
            // Away from the fades, each channel still holds its own level.
            let middle = &played[played_frames / 2 * CHANNELS..][..CHANNELS];
            for (index, sample) in middle.iter().enumerate() {
                let expected = f32::from_i16_sample((index as i16 + 1) * 1_000);
                assert!(
                    (sample - expected).abs() < 0.01,
                    "{input_rate} Hz channel {index}: expected {expected}, got {sample}"
                );
            }
        }
    }

    /// The levels are constant, so the fades are all that changes them, and a late, missing or
    /// short one clicks.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_sound_keeps_its_length_and_its_fades_at_every_rate() {
        const LEVELS: [i16; 2] = [16_384, -8_192];
        let mut failures = Vec::new();
        // The rates of the file and the device, the frames of the file, and the frames that
        // take as long on the device. A chunk holds 480 mono or 240 stereo frames.
        for (input_rate, output_rate, frames, length) in [
            (8_000, 192_000, 37, 888),
            (8_000, 192_000, 9_600, 230_400),
            (192_000, 8_000, 37, 2),
            (192_000, 8_000, 48_000, 2_000),
            (44_100, 48_000, 37, 41),
            (44_100, 48_000, 9_600, 10_449),
            (44_100, 48_000, 10_070, 10_961),
            (48_000, 44_100, 37, 34),
            (48_000, 44_100, 9_610, 8_830),
            (48_000, 48_000, 37, 37),
            (48_000, 48_000, 9_610, 9_610),
        ] {
            for channels in [1, 2] {
                let sound = LEVELS[..channels].repeat(frames);
                let sound = make_i16_wav(channels as u16, input_rate, &sound);
                // Room for more than the sound, or a sound that is too long would wait.
                let (producer, mut consumer) = RingBuffer::<f32>::new(2 * length + 40_000);
                let canceled = Arc::new(AtomicBool::new(false));
                processor(
                    open_frame_source(sound).unwrap(),
                    Arc::new(AtomicF32::new(1.0)),
                    BlockingRingBufferOutput::new(
                        producer,
                        Arc::new(Condvar::new()),
                        canceled.clone(),
                    ),
                    channels,
                    output_rate,
                    canceled,
                )
                .unwrap();
                let written = consumer.slots();
                let played: Vec<f32> = consumer.read_chunk(written).unwrap().into_iter().collect();

                let name = format!("{frames} x {channels}, {input_rate} to {output_rate} Hz");
                if played.len() != length * channels {
                    failures.push(format!("{name}: {} frames", played.len() / channels));
                }
                // The resampler rounds off the edges of a sound. A short one is only checked
                // in its middle, and one of two frames is all edge.
                let (tolerance, first, last) = if input_rate as usize == output_rate {
                    (1e-4, 0, length)
                } else if length > 1_000 {
                    (0.06, 0, length)
                } else if length > 2 {
                    (0.06, length / 2, length / 2 + 1)
                } else {
                    (0.06, 0, 0)
                };
                let fade = length as f32 / 100.0;
                let wrong = (first..last).find_map(|index| {
                    let gain = (index.min(length - index) as f32 / fade).min(1.0);
                    (0..channels).find_map(|channel| {
                        let sample = played.get(index * channels + channel).copied();
                        let expected = LEVELS[channel] as f32 / i16::MAX as f32 * gain;
                        let is_right = sample.is_some_and(|s| (s - expected).abs() < tolerance);
                        (!is_right).then_some((index, channel, sample, expected))
                    })
                });
                if let Some((index, channel, sample, expected)) = wrong {
                    failures.push(format!(
                        "{name}: {sample:?} at {index} on channel {channel}, not {expected}"
                    ));
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn test_downmix_interleaved_stereo_math() {
        let input = [1200_i16, -200_i16, 3000_i16, 1000_i16];
        let mut output = [0_i16; FRAME_SIZE];

        downmix_interleaved_to_mono(&input, 2, 2, &mut output);

        assert_eq!(output[0], 500);
        assert_eq!(output[1], 2000);
    }

    #[test]
    fn test_downmix_interleaved_multichannel_math() {
        let input = [
            300_i16, 600_i16, 900_i16, 1200_i16, -400_i16, -800_i16, -1200_i16, -1600_i16,
        ];
        let mut output = [0_i16; FRAME_SIZE];

        downmix_interleaved_to_mono(&input, 4, 2, &mut output);

        assert_eq!(output[0], 750);
        assert_eq!(output[1], -1000);
    }

    #[tokio::test]
    async fn wav_to_sea_rejects_unsupported_channel_count() {
        let result = wav_to_sea(make_wav_header(u16::MAX, 48_000, 1, 16), 5.0).await;

        assert!(
            matches!(
                result,
                Err(Error::AudioFile(AudioFileError::UnsupportedFormat {
                    channels: u16::MAX,
                    sample_rate: 48_000
                }))
            ),
            "65,535 channels must be rejected: {result:?}"
        );
    }

    #[tokio::test]
    async fn test_wav_to_sea_produces_decodable_downmixed_padded_frame() {
        let wav = make_i16_wav(2, 48_000, &[10_000, -2_000, 3_000, 1_000, -4_000, -8_000]);

        let sea = wav_to_sea(wav, 8.0).await.unwrap();
        let header = SeaFileHeader::from_frame(&sea[..14]).unwrap();
        assert_eq!(header.channels, 1);
        assert_eq!(header.sample_rate, 48_000);
        assert_eq!(header.frames_per_chunk, FRAME_SIZE as u16);
        assert!(header.chunk_size > 0);
        let chunk_size = header.chunk_size as usize;

        let mut decoder = SeaDecoder::new(header).unwrap();
        let mut decoded = [0_i16; FRAME_SIZE];
        decoder
            .decode_frame(&sea[14..14 + chunk_size], &mut decoded)
            .unwrap();

        assert_i16_close(decoded[0], 4_000, 750);
        assert_i16_close(decoded[1], 2_000, 750);
        assert_i16_close(decoded[2], -6_000, 750);

        let padded_tail = &decoded[10..];
        let tail_rms = (padded_tail
            .iter()
            .map(|&sample| f64::from(sample).powi(2))
            .sum::<f64>()
            / padded_tail.len() as f64)
            .sqrt();
        assert!(
            tail_rms < 200.0,
            "padded tail should be near silence, got RMS {tail_rms}"
        );
    }
}
