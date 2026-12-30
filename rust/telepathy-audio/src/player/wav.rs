use super::source::AudioFrameSource;
use crate::error::{AudioFileError, Error};
use crate::format::AudioFormat;
use cpal::SampleFormat;
use nnnoiseless::FRAME_SIZE;
use std::ops::Range;

/// Scales samples of each WAV format to the range of the target type.
pub(super) trait SampleConversion: Sized {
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

pub(super) struct WavFrameSource {
    bytes: Vec<u8>,
    header: AudioHeader,
    position: usize, // Current byte offset in the data section
}

impl WavFrameSource {
    pub(super) fn new(bytes: Vec<u8>, header: AudioHeader) -> Self {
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

/// Audio file header information parsed from WAV format.
pub(super) struct AudioHeader {
    pub(super) format: AudioFormat,
    pub(super) sample_format: SampleFormat,
    /// Where the samples are in the file.
    pub(super) data: Range<usize>,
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

/// Unpacks whole frames, zeroes the rest of `output` and returns the number of
/// frames.
pub(super) fn unpack_wav_frame<T: SampleConversion + Clone>(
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
