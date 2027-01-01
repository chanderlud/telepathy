use cpal::SampleFormat;
use std::error::Error as _;
use telepathy_audio::Error;
use telepathy_audio::devices::{DeviceDirection, DeviceError};
use telepathy_audio::error::{
    AudioFileError, ChannelError, ConfigError, ProcessingError, StreamDirection, StreamError,
    TaskError, is_stream_diagnostic,
};
use telepathy_audio::sea::codec::SeaError;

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
