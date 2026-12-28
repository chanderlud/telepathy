//! Error types for audio operations.

use crate::devices::DeviceError;
use crate::sea::codec::common::SeaError;
use cpal::{SampleFormat, SupportedStreamConfig};

/// Comprehensive error type for audio operations.
#[derive(Debug)]
pub enum Error {
    Device(DeviceError),
    Stream(StreamError),
    Processing(ProcessingError),
    Channel(ChannelError),
    Config(ConfigError),
    Task(TaskError),
    AudioFile(AudioFileError),
    #[cfg(target_family = "wasm")]
    Wasm(WasmError),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Device(inner) => write!(f, "device error: {}", inner),
            Error::Stream(inner) => write!(f, "stream error: {}", inner),
            Error::Processing(inner) => write!(f, "processing error: {}", inner),
            Error::Channel(inner) => write!(f, "channel error: {}", inner),
            Error::Config(inner) => write!(f, "configuration error: {}", inner),
            Error::Task(inner) => write!(f, "task error: {}", inner),
            Error::AudioFile(inner) => write!(f, "audio file error: {}", inner),
            #[cfg(target_family = "wasm")]
            Error::Wasm(inner) => write!(f, "wasm error: {}", inner),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Device(inner) => Some(inner),
            Error::Stream(inner) => Some(inner),
            Error::Processing(inner) => Some(inner),
            Error::Channel(inner) => Some(inner),
            Error::Config(inner) => Some(inner),
            Error::Task(inner) => Some(inner),
            Error::AudioFile(inner) => Some(inner),
            #[cfg(target_family = "wasm")]
            Error::Wasm(inner) => Some(inner),
        }
    }
}

// ---- Conversions from external errors ----

impl From<DeviceError> for Error {
    fn from(e: DeviceError) -> Self {
        Error::Device(e)
    }
}

impl From<rubato::ResamplerConstructionError> for Error {
    fn from(err: rubato::ResamplerConstructionError) -> Self {
        Error::Processing(ProcessingError::ResamplerConstruction(err))
    }
}

impl From<rubato::ResampleError> for Error {
    fn from(err: rubato::ResampleError) -> Self {
        Error::Processing(ProcessingError::Resample(err))
    }
}

impl From<audioadapter_buffers::SizeError> for Error {
    fn from(err: audioadapter_buffers::SizeError) -> Self {
        Error::Processing(ProcessingError::Buffer(err))
    }
}

impl From<std::array::TryFromSliceError> for Error {
    fn from(err: std::array::TryFromSliceError) -> Self {
        Error::Processing(ProcessingError::Slice(err))
    }
}

impl From<SeaError> for Error {
    fn from(err: SeaError) -> Self {
        Error::Processing(ProcessingError::Codec(err))
    }
}

impl From<rtrb::chunks::ChunkError> for Error {
    fn from(err: rtrb::chunks::ChunkError) -> Self {
        Error::Channel(ChannelError::Chunk(err))
    }
}

impl From<tokio::task::JoinError> for Error {
    fn from(err: tokio::task::JoinError) -> Self {
        Error::Task(TaskError::Join(err))
    }
}

#[cfg(target_family = "wasm")]
impl From<tokio::sync::oneshot::error::RecvError> for Error {
    fn from(err: tokio::sync::oneshot::error::RecvError) -> Self {
        Error::Task(TaskError::OneshotReceive(err))
    }
}

#[cfg(target_family = "wasm")]
impl From<WasmError> for Error {
    fn from(err: WasmError) -> Self {
        Error::Wasm(err)
    }
}

#[cfg(target_family = "wasm")]
impl From<wasm_bindgen::JsValue> for Error {
    fn from(err: wasm_bindgen::JsValue) -> Self {
        Error::Wasm(WasmError::JavaScript(format!("{:?}", err)))
    }
}

// ---- Stream ----

/// Failures to build or start the player's output stream.
#[derive(Debug)]
pub enum StreamError {
    BuildOutputStream {
        config: Option<SupportedStreamConfig>,
        source: cpal::Error,
    },
    Play {
        direction: StreamDirection,
        source: cpal::Error,
    },
}

impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StreamError::BuildOutputStream { source, .. } => {
                write!(f, "failed to build output stream: {}", source)
            }
            StreamError::Play { direction, source } => {
                write!(
                    f,
                    "failed to start {} stream playback: {}",
                    direction, source
                )
            }
        }
    }
}

impl std::error::Error for StreamError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StreamError::BuildOutputStream { source, .. } | StreamError::Play { source, .. } => {
                Some(source)
            }
        }
    }
}

/// Whether a stream failure refers to an input or output stream.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum StreamDirection {
    Input,
    Output,
}

impl std::fmt::Display for StreamDirection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StreamDirection::Input => f.write_str("input"),
            StreamDirection::Output => f.write_str("output"),
        }
    }
}

// ---- Processing ----

/// Failures raised by audio processing (resampling, decoding, conversion).
#[derive(Debug)]
pub enum ProcessingError {
    ResamplerConstruction(rubato::ResamplerConstructionError),
    Resample(rubato::ResampleError),
    Buffer(audioadapter_buffers::SizeError),
    Slice(std::array::TryFromSliceError),
    Codec(SeaError),
    ResamplerZeroChannels,
    /// A processor thread panicked.
    Panicked(String),
}

impl std::fmt::Display for ProcessingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProcessingError::ResamplerConstruction(err) => {
                write!(f, "resampler construction error: {}", err)
            }
            ProcessingError::Resample(err) => write!(f, "resample error: {}", err),
            ProcessingError::Buffer(err) => write!(f, "audio buffer error: {}", err),
            ProcessingError::Slice(err) => write!(f, "slice conversion error: {}", err),
            ProcessingError::Codec(err) => write!(f, "codec error: {}", err),
            ProcessingError::ResamplerZeroChannels => {
                write!(f, "resampler requires > 0 channels")
            }
            ProcessingError::Panicked(message) => write!(f, "processor panicked: {}", message),
        }
    }
}

impl std::error::Error for ProcessingError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ProcessingError::ResamplerConstruction(err) => Some(err),
            ProcessingError::Resample(err) => Some(err),
            ProcessingError::Buffer(err) => Some(err),
            ProcessingError::Slice(err) => Some(err),
            ProcessingError::Codec(err) => Some(err),
            ProcessingError::ResamplerZeroChannels | ProcessingError::Panicked(_) => None,
        }
    }
}

// ---- Channel ----

/// Failures raised by inter-thread channel/ring-buffer operations.
#[derive(Debug)]
pub enum ChannelError {
    Chunk(rtrb::chunks::ChunkError),
    /// Blocking ring-buffer write canceled via the cancellation flag.
    BlockingWriteCanceled,
    /// The consumer side of a ring buffer was dropped before the producer finished.
    ConsumerAbandoned,
    /// A data source returned an `io::Error` from `recv`.
    DataSourceFailed(std::io::Error),
    /// A data sink returned an `io::Error` from `send`.
    DataSinkFailed(std::io::Error),
}

impl std::fmt::Display for ChannelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChannelError::Chunk(err) => write!(f, "chunk error: {}", err),
            ChannelError::BlockingWriteCanceled => write!(f, "blocking ring-buffer write canceled"),
            ChannelError::ConsumerAbandoned => write!(f, "ring-buffer consumer abandoned"),
            ChannelError::DataSourceFailed(err) => {
                write!(f, "audio data source failed: {}", err)
            }
            ChannelError::DataSinkFailed(err) => write!(f, "audio data sink failed: {}", err),
        }
    }
}

impl std::error::Error for ChannelError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ChannelError::Chunk(err) => Some(err),
            ChannelError::DataSourceFailed(err) | ChannelError::DataSinkFailed(err) => Some(err),
            ChannelError::BlockingWriteCanceled | ChannelError::ConsumerAbandoned => None,
        }
    }
}

// ---- Config ----

/// Failures raised by invalid builder configuration.
#[derive(Debug)]
pub enum ConfigError {
    /// An input builder has no data sink set via `callback()` or `sink()`.
    MissingDataSink,
    /// An output builder has no data source set via `source()`.
    MissingDataSource,
    /// A WASM input builder has no `WebAudioWrapper` set.
    MissingWebAudioWrapper,
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::MissingDataSink => {
                write!(
                    f,
                    "a data sink must be set via callback() or sink() before build()"
                )
            }
            ConfigError::MissingDataSource => {
                write!(f, "a data source must be set via source() before build()")
            }
            ConfigError::MissingWebAudioWrapper => write!(
                f,
                "WebAudioWrapper must be set via web_audio_wrapper() before calling build() on WASM targets"
            ),
        }
    }
}

impl std::error::Error for ConfigError {}

// ---- Task ----

/// Failures raised by spawned task lifecycles (join/init/teardown).
#[derive(Debug)]
pub enum TaskError {
    Join(tokio::task::JoinError),
    /// A playback task dropped its initialization oneshot without sending a result.
    PlaybackInitChannelClosed,
    /// A WASM oneshot receive failed.
    #[cfg(target_family = "wasm")]
    OneshotReceive(tokio::sync::oneshot::error::RecvError),
}

impl std::fmt::Display for TaskError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TaskError::Join(err) => write!(f, "task join error: {}", err),
            TaskError::PlaybackInitChannelClosed => {
                write!(
                    f,
                    "playback task terminated unexpectedly before initialization"
                )
            }
            #[cfg(target_family = "wasm")]
            TaskError::OneshotReceive(err) => {
                write!(f, "wasm blocking task channel closed: {}", err)
            }
        }
    }
}

impl std::error::Error for TaskError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            TaskError::Join(err) => Some(err),
            #[cfg(target_family = "wasm")]
            TaskError::OneshotReceive(err) => Some(err),
            TaskError::PlaybackInitChannelClosed => None,
        }
    }
}

// ---- AudioFile ----

/// Failures raised when parsing a WAV or SEA file.
#[derive(Debug)]
pub enum AudioFileError {
    /// Decoding this file would exceed the player's bounded in-memory frame limit.
    TooLarge {
        /// Number of encoded SEA frames.
        actual: usize,
        limit: usize,
    },
    /// The byte buffer is shorter than the minimum required for a valid header.
    TooShort {
        /// Actual byte length of the input buffer.
        actual: usize,
        required: usize,
    },
    /// The WAV signature (RIFF/WAVE) is missing or invalid.
    InvalidSignature,
    /// The WAV has no usable `fmt ` chunk before its samples, or no `data` chunk.
    MissingChunk { id: &'static str },
    /// The WAV `(audio_format, bits_per_sample)` pair is not supported.
    UnsupportedSampleFormat {
        /// WAV `audio_format` value (1 = PCM, 3 = IEEE float).
        audio_format: u16,
        bits_per_sample: u16,
    },
    /// The WAV header advertises zero channels.
    ZeroChannels,
    /// The WAV header advertises zero sample rate.
    ZeroSampleRate,
    /// The channel count or sample rate is outside the range playback supports.
    UnsupportedFormat {
        channels: u16,
        /// Sample rate in Hz from the file header.
        sample_rate: u32,
    },
    /// The file ends before its first complete audio frame.
    NoAudio,
    /// A WAV sample is shorter than the bytes-per-sample for its declared format.
    InvalidSampleBytes {
        sample_format: SampleFormat,
        bytes_per_sample: usize,
        actual: usize,
    },
    /// The declared WAV sample format cannot be unpacked.
    UnknownSampleFormat(SampleFormat),
    /// The SEA codec returned an error during file/header parsing.
    Codec(SeaError),
}

impl std::fmt::Display for AudioFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AudioFileError::TooLarge { actual, limit } => write!(
                f,
                "audio file contains too many frames: got {}, limit {}",
                actual, limit
            ),
            AudioFileError::TooShort { actual, required } => write!(
                f,
                "audio file is too short: got {} bytes, need at least {}",
                actual, required
            ),
            AudioFileError::InvalidSignature => {
                write!(f, "missing or invalid RIFF/WAVE signature")
            }
            AudioFileError::MissingChunk { id } => {
                write!(f, "WAV file has no usable {:?} chunk", id.trim_end())
            }
            AudioFileError::UnsupportedSampleFormat {
                audio_format,
                bits_per_sample,
            } => write!(
                f,
                "unsupported WAV sample format: audio_format={}, bits_per_sample={}",
                audio_format, bits_per_sample
            ),
            AudioFileError::ZeroChannels => write!(f, "WAV header reports zero channels"),
            AudioFileError::ZeroSampleRate => write!(f, "WAV header reports zero sample rate"),
            AudioFileError::UnsupportedFormat {
                channels,
                sample_rate,
            } => write!(
                f,
                "unsupported audio format: {} channels at {} Hz",
                channels, sample_rate
            ),
            AudioFileError::NoAudio => write!(f, "audio file contains no audio"),
            AudioFileError::InvalidSampleBytes {
                sample_format,
                bytes_per_sample,
                actual,
            } => write!(
                f,
                "invalid {} sample: expected {} bytes, got {}",
                sample_format, bytes_per_sample, actual
            ),
            AudioFileError::UnknownSampleFormat(sample_format) => {
                write!(f, "unsupported sample format: {:?}", sample_format)
            }
            AudioFileError::Codec(err) => write!(f, "SEA codec error: {}", err),
        }
    }
}

impl std::error::Error for AudioFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            AudioFileError::Codec(err) => Some(err),
            _ => None,
        }
    }
}

// ---- Wasm ----

/// WASM-only failures around threading, browser interop, or async tasks.
#[cfg(target_family = "wasm")]
#[derive(Debug)]
pub enum WasmError {
    /// A JS-side error bubbled up via `wasm_bindgen`.
    JavaScript(String),
    /// The user or the browser refused access to the microphone.
    MicrophoneRefused,
    /// `thread::spawn` panicked (typically because `SharedArrayBuffer` is unavailable).
    ThreadSpawnPanic {
        reason: SpawnFailureReason,
        message: Option<String>,
    },
}

#[cfg(target_family = "wasm")]
impl std::fmt::Display for WasmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WasmError::JavaScript(value) => write!(f, "JavaScript error: {:?}", value),
            WasmError::MicrophoneRefused => write!(f, "microphone access was refused"),
            WasmError::ThreadSpawnPanic { reason, message } => {
                if let Some(msg) = message {
                    write!(f, "wasm thread spawn panicked ({}): {}", reason, msg)
                } else {
                    write!(f, "wasm thread spawn panicked: {}", reason)
                }
            }
        }
    }
}

#[cfg(target_family = "wasm")]
impl std::error::Error for WasmError {}

/// Classifies why a `thread::spawn` call panicked on WASM.
#[cfg(target_family = "wasm")]
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum SpawnFailureReason {
    /// No COOP/COEP headers; `SharedArrayBuffer` is unavailable.
    SharedArrayBufferUnavailable,
    /// `spawn` panicked for some other reason.
    Other,
}

#[cfg(target_family = "wasm")]
impl std::fmt::Display for SpawnFailureReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SpawnFailureReason::SharedArrayBufferUnavailable => write!(
                f,
                "threading unavailable (missing SharedArrayBuffer / COOP-COEP headers)"
            ),
            SpawnFailureReason::Other => write!(f, "spawn panicked for an unknown reason"),
        }
    }
}

/// Conditions that cpal reports through the error callback while the stream keeps
/// running. `RealtimeDenied` means that the audio thread continues at normal priority,
/// `Xrun` that it missed a buffer deadline, and `DeviceChanged` that the stream moved to
/// another device.
pub fn is_stream_diagnostic(error: &cpal::Error) -> bool {
    matches!(
        error.kind(),
        cpal::ErrorKind::RealtimeDenied | cpal::ErrorKind::Xrun | cpal::ErrorKind::DeviceChanged
    )
}

/// Tells a missing `SharedArrayBuffer` from other spawn panics by the panic
/// message.
#[cfg(target_family = "wasm")]
pub(crate) fn classify_panic_payload(panic_info: Box<dyn std::any::Any + Send>) -> WasmError {
    if let Some(s) = panic_info.downcast_ref::<&'static str>() {
        if s.contains("SharedArrayBuffer") || s.contains("COOP") || s.contains("COEP") {
            return WasmError::ThreadSpawnPanic {
                reason: SpawnFailureReason::SharedArrayBufferUnavailable,
                message: Some((*s).to_string()),
            };
        }
        return WasmError::ThreadSpawnPanic {
            reason: SpawnFailureReason::Other,
            message: Some((*s).to_string()),
        };
    }
    if let Some(s) = panic_info.downcast_ref::<String>() {
        if s.contains("SharedArrayBuffer") || s.contains("COOP") || s.contains("COEP") {
            return WasmError::ThreadSpawnPanic {
                reason: SpawnFailureReason::SharedArrayBufferUnavailable,
                message: Some(s.clone()),
            };
        }
        return WasmError::ThreadSpawnPanic {
            reason: SpawnFailureReason::Other,
            message: Some(s.clone()),
        };
    }
    WasmError::ThreadSpawnPanic {
        reason: SpawnFailureReason::Other,
        message: None,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::DeviceDirection;
    use std::error::Error as _;

    fn device_failure() -> cpal::Error {
        cpal::Error::with_message(cpal::ErrorKind::DeviceBusy, "used by another app")
    }

    fn io_failure() -> std::io::Error {
        std::io::Error::other("the call ended")
    }

    /// The app shows these messages, so each names what failed, and the reason is
    /// reachable through `source`.
    #[tokio::test]
    async fn errors_say_what_failed_and_keep_the_reason() {
        let canceled_task = tokio::spawn(std::future::pending::<()>());
        canceled_task.abort();
        let cases: Vec<(Error, &str, Option<&str>)> = vec![
            (
                DeviceError::DefaultConfig {
                    direction: DeviceDirection::Input,
                    source: device_failure(),
                }
                .into(),
                "default input stream config",
                Some("used by another app"),
            ),
            (
                DeviceError::DeviceNotFound {
                    direction: DeviceDirection::Output,
                    id: "alsa:hw".to_string(),
                }
                .into(),
                "output device not found: alsa:hw",
                None,
            ),
            (
                Error::Stream(StreamError::BuildOutputStream {
                    config: None,
                    source: device_failure(),
                }),
                "build output stream",
                Some("used by another app"),
            ),
            (
                Error::Stream(StreamError::Play {
                    direction: StreamDirection::Input,
                    source: device_failure(),
                }),
                "start input stream",
                Some("used by another app"),
            ),
            (
                SeaError::InvalidFrame.into(),
                "codec error",
                Some("invalid SEA frame"),
            ),
            (
                DeviceError::NoDefaultDevice {
                    direction: DeviceDirection::Input,
                }
                .into(),
                "no default input device",
                None,
            ),
            (
                DeviceError::EnumerateInput(device_failure()).into(),
                "enumerate input devices",
                Some("used by another app"),
            ),
            (
                DeviceError::EnumerateOutput(device_failure()).into(),
                "enumerate output devices",
                Some("used by another app"),
            ),
            (
                DeviceError::InvalidDeviceId {
                    direction: DeviceDirection::Output,
                    id: "Kopfhörer".to_string(),
                    parse: "Kopfhörer".parse::<cpal::DeviceId>().unwrap_err(),
                }
                .into(),
                "invalid output device ID \"Kopfhörer\"",
                Some("failed to parse device ID"),
            ),
            (
                DeviceError::UnsupportedSampleFormat {
                    direction: DeviceDirection::Input,
                    sample_format: SampleFormat::I24,
                }
                .into(),
                "sample format I24 for input device",
                None,
            ),
            (
                DeviceError::BuildInputStream {
                    config: None,
                    source: device_failure(),
                }
                .into(),
                "build input stream",
                Some("used by another app"),
            ),
            (
                DeviceError::BuildOutputStream {
                    config: None,
                    source: device_failure(),
                }
                .into(),
                "build output stream",
                Some("used by another app"),
            ),
            (
                DeviceError::StreamPlay {
                    direction: DeviceDirection::Output,
                    source: device_failure(),
                }
                .into(),
                "start output stream",
                Some("used by another app"),
            ),
            (
                DeviceError::Other {
                    operation: "a device change",
                    source: device_failure(),
                }
                .into(),
                "during a device change",
                Some("used by another app"),
            ),
            (DeviceError::NoOutputDevice.into(), "no output device", None),
            (
                Error::Stream(StreamError::Play {
                    direction: StreamDirection::Output,
                    source: device_failure(),
                }),
                "start output stream",
                Some("used by another app"),
            ),
            (
                rubato::ResamplerConstructionError::InvalidChunkSize(0).into(),
                "resampler construction",
                Some("chunk_size"),
            ),
            (
                rubato::ResampleError::WrongNumberOfInputChannels {
                    expected: 2,
                    actual: 1,
                }
                .into(),
                "resample error",
                Some("channels"),
            ),
            (
                audioadapter_buffers::SizeError::Total {
                    actual: 479,
                    required: 480,
                }
                .into(),
                "buffer error",
                Some("479"),
            ),
            (
                <[u8; 2]>::try_from(&[0_u8][..]).unwrap_err().into(),
                "slice conversion",
                Some("slice"),
            ),
            (
                rtrb::chunks::ChunkError::TooFewSlots(3).into(),
                "chunk error",
                Some("too few slots"),
            ),
            (
                Error::Channel(ChannelError::BlockingWriteCanceled),
                "write canceled",
                None,
            ),
            (
                Error::Processing(ProcessingError::Panicked("index out of range".to_string())),
                "panicked: index out of range",
                None,
            ),
            (
                Error::Processing(ProcessingError::ResamplerZeroChannels),
                "requires > 0 channels",
                None,
            ),
            (
                Error::Channel(ChannelError::DataSinkFailed(io_failure())),
                "sink failed",
                Some("the call ended"),
            ),
            (
                Error::Channel(ChannelError::DataSourceFailed(io_failure())),
                "source failed",
                Some("the call ended"),
            ),
            (
                Error::Channel(ChannelError::ConsumerAbandoned),
                "abandoned",
                None,
            ),
            (
                Error::Config(ConfigError::MissingDataSink),
                "data sink",
                None,
            ),
            (
                Error::Config(ConfigError::MissingDataSource),
                "data source",
                None,
            ),
            (
                Error::Task(TaskError::PlaybackInitChannelClosed),
                "before initialization",
                None,
            ),
            (
                canceled_task.await.unwrap_err().into(),
                "cancelled",
                Some("was cancelled"),
            ),
            (
                Error::AudioFile(AudioFileError::UnsupportedFormat {
                    channels: 9,
                    sample_rate: 44_100,
                }),
                "9 channels at 44100 Hz",
                None,
            ),
            (
                Error::AudioFile(AudioFileError::MissingChunk { id: "fmt " }),
                "no usable \"fmt\" chunk",
                None,
            ),
            (
                Error::AudioFile(AudioFileError::TooLarge {
                    actual: 6_001,
                    limit: 6_000,
                }),
                "too many frames: got 6001, limit 6000",
                None,
            ),
            (
                Error::AudioFile(AudioFileError::TooShort {
                    actual: 12,
                    required: 44,
                }),
                "got 12 bytes, need at least 44",
                None,
            ),
            (
                Error::AudioFile(AudioFileError::UnsupportedSampleFormat {
                    audio_format: 1,
                    bits_per_sample: 24,
                }),
                "audio_format=1, bits_per_sample=24",
                None,
            ),
            (
                Error::AudioFile(AudioFileError::ZeroChannels),
                "zero channels",
                None,
            ),
            (
                Error::AudioFile(AudioFileError::ZeroSampleRate),
                "zero sample rate",
                None,
            ),
            (
                Error::AudioFile(AudioFileError::Codec(SeaError::UnsupportedVersion)),
                "SEA codec error",
                Some("unsupported SEA version"),
            ),
        ];

        for (error, message, reason) in cases {
            let text = error.to_string();
            assert!(text.contains(message), "{text:?} does not say {message:?}");
            let inner = error.source().expect("the wrapped error is the source");
            assert!(text.ends_with(&inner.to_string()), "{text:?} drops {inner}");
            let innermost = inner.source().map(|source| source.to_string());
            assert_eq!(
                innermost
                    .as_ref()
                    .map(|text| reason.is_some_and(|reason| text.contains(reason))),
                reason.map(|_| true),
                "{text:?} has the reason {innermost:?}"
            );
            // An ID that cannot be parsed is shown itself instead of the reason.
            if !matches!(error, Error::Device(DeviceError::InvalidDeviceId { .. })) {
                assert!(text.ends_with(&innermost.unwrap_or_default()), "{text:?}");
            }
        }
    }

    #[test]
    fn only_reports_from_a_running_stream_are_diagnostics() {
        for (kind, expected) in [
            (cpal::ErrorKind::Xrun, true),
            (cpal::ErrorKind::RealtimeDenied, true),
            (cpal::ErrorKind::DeviceChanged, true),
            (cpal::ErrorKind::DeviceNotAvailable, false),
            (cpal::ErrorKind::StreamInvalidated, false),
            (cpal::ErrorKind::BackendError, false),
        ] {
            assert_eq!(is_stream_diagnostic(&kind.into()), expected, "{kind:?}");
        }
    }
}
