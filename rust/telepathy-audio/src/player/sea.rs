use super::source::AudioFrameSource;
use super::task::spawn_cpu_task;
use super::wav::{AudioHeader, unpack_wav_frame};
use crate::error::{AudioFileError, Error};
use crate::format::AudioFormat;
use crate::sea::codec::file::SeaFileHeader;
use crate::sea::decoder::SeaDecoder;
use crate::sea::encoder::{EncoderSettings, SeaEncoder};
use bytes::BytesMut;
use cpal::SampleFormat;
use nnnoiseless::FRAME_SIZE;
#[cfg(not(target_family = "wasm"))]
use std::time::Instant;
use tracing::info;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

/// One minute of mono audio at 48 kHz, which bounds the memory a SEA file decodes
/// to.
const MAX_DECODED_SEA_FRAMES: usize = 60 * 48_000 / FRAME_SIZE;

pub(super) struct DecodedFrameSource {
    samples: Vec<[i16; FRAME_SIZE]>,
    format: AudioFormat,
    position: usize, // Current frame index
}

impl DecodedFrameSource {
    pub(super) fn new(samples: Vec<[i16; FRAME_SIZE]>, format: AudioFormat) -> Self {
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

/// Encodes a WAV file as SEA, with all channels averaged into one. `residual_bits` goes
/// from 1.0 to 8.0, and higher values give better quality and a larger file.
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

/// Decodes a whole SEA file the way the player does, to refuse one that would not play.
pub fn check_sea_file(bytes: &[u8]) -> Result<(), Error> {
    if decode_sea(bytes)?.total_frame_count() == 0 {
        return Err(Error::AudioFile(AudioFileError::NoAudio));
    }
    Ok(())
}

pub(super) fn decode_sea(bytes: &[u8]) -> Result<DecodedFrameSource, Error> {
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

pub(super) fn downmix_interleaved_to_mono(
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

pub(super) fn validate_sea_frame_count(frame_count: usize) -> Result<(), Error> {
    if frame_count > MAX_DECODED_SEA_FRAMES {
        return Err(Error::AudioFile(AudioFileError::TooLarge {
            actual: frame_count,
            limit: MAX_DECODED_SEA_FRAMES,
        }));
    }
    Ok(())
}
