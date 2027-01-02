use crate::sea::codec::SeaError;
use cpal::SampleFormat;

/// Failures raised when parsing a WAV or SEA file.
#[derive(Debug)]
#[non_exhaustive]
pub enum AudioFileError {
    /// Decoding this file would exceed the player's bounded in-memory frame limit.
    TooLarge {
        /// Number of encoded SEA frames.
        actual: usize,
        /// Most frames that the player decodes.
        limit: usize,
    },
    /// The byte buffer is shorter than the minimum required for a valid header.
    TooShort {
        /// Actual byte length of the input buffer.
        actual: usize,
        /// Fewest bytes that a file can have.
        required: usize,
    },
    /// The WAV signature (RIFF/WAVE) is missing or invalid.
    InvalidSignature,
    /// The WAV has no usable `fmt ` chunk before its samples, or no `data` chunk.
    MissingChunk {
        /// The four-character ID of the chunk.
        id: &'static str,
    },
    /// The WAV `(audio_format, bits_per_sample)` pair is not supported.
    UnsupportedSampleFormat {
        /// WAV `audio_format` value (1 = PCM, 3 = IEEE float).
        audio_format: u16,
        /// Bits per sample from the file header.
        bits_per_sample: u16,
    },
    /// The WAV header advertises zero channels.
    ZeroChannels,
    /// The WAV header advertises zero sample rate.
    ZeroSampleRate,
    /// The channel count or sample rate is outside the range playback supports.
    UnsupportedFormat {
        /// Channel count from the file header.
        channels: u16,
        /// Sample rate in Hz from the file header.
        sample_rate: u32,
    },
    /// The file ends before its first complete audio frame.
    NoAudio,
    /// A WAV sample is shorter than the bytes-per-sample for its declared format.
    InvalidSampleBytes {
        /// The format that the header declares.
        sample_format: SampleFormat,
        /// The size of a sample in that format.
        bytes_per_sample: usize,
        /// The number of bytes that were left.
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
