//! Opens streams on a cpal device, in whichever sample format the device uses.

use super::{DeviceDirection, DeviceError};
use crate::dsp::{hann_fade_in, hann_fade_out};
use crate::io::StreamErrorCallback;
#[cfg(not(target_family = "wasm"))]
use crate::processor::RingBufferSender;
use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{
    Device, FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig,
    SupportedStreamConfig,
};
use rtrb::Consumer;
use rtrb::chunks::ChunkError;
use tracing::error;

/// Calls the generic function with the sample type that the format stands for.
macro_rules! build_for_format {
    ($sample_format:expr, $direction:expr, $build:ident $arguments:tt) => {
        match $sample_format {
            SampleFormat::I8 => $build::<i8> $arguments,
            SampleFormat::I16 => $build::<i16> $arguments,
            SampleFormat::I32 => $build::<i32> $arguments,
            SampleFormat::I64 => $build::<i64> $arguments,
            SampleFormat::U8 => $build::<u8> $arguments,
            SampleFormat::U16 => $build::<u16> $arguments,
            SampleFormat::U32 => $build::<u32> $arguments,
            SampleFormat::U64 => $build::<u64> $arguments,
            SampleFormat::F32 => $build::<f32> $arguments,
            SampleFormat::F64 => $build::<f64> $arguments,
            sample_format => Err(DeviceError::UnsupportedSampleFormat {
                direction: $direction,
                sample_format,
            }),
        }
    };
}

/// Samples in the fade that hides the click when an output stream runs dry or
/// recovers, 1 ms at 48 kHz.
const TRANSITION_LENGTH: usize = 48;

/// Starts to capture into `sender`.
#[cfg(not(target_family = "wasm"))]
pub(super) fn open_input_stream(
    device: &Device,
    config: SupportedStreamConfig,
    sender: RingBufferSender,
    error_callback: Option<StreamErrorCallback>,
) -> Result<Stream, DeviceError> {
    let stream = build_for_format!(
        config.sample_format(),
        DeviceDirection::Input,
        build_input_stream(device, config.into(), sender, error_callback)
    )?;
    stream.play().map_err(|source| DeviceError::StreamPlay {
        direction: DeviceDirection::Input,
        source,
    })?;
    Ok(stream)
}

/// Starts to play from `consumer`.
pub(super) fn open_output_stream(
    device: &Device,
    config: SupportedStreamConfig,
    consumer: Consumer<f32>,
    error_callback: Option<StreamErrorCallback>,
) -> Result<Stream, DeviceError> {
    let stream = build_for_format!(
        config.sample_format(),
        DeviceDirection::Output,
        build_output_stream(device, config.into(), consumer, error_callback)
    )?;
    stream.play().map_err(|source| DeviceError::StreamPlay {
        direction: DeviceDirection::Output,
        source,
    })?;
    Ok(stream)
}

/// Captures the first channel of each frame.
#[cfg(not(target_family = "wasm"))]
fn build_input_stream<T>(
    device: &Device,
    config: StreamConfig,
    mut sender: RingBufferSender,
    mut error_callback: Option<StreamErrorCallback>,
) -> Result<Stream, DeviceError>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &_| {
                let samples = data
                    .chunks(channels)
                    .map(|frame| f32::from_sample(frame[0]));
                sender.write(data.len() / channels, samples);
            },
            move |err| {
                if let Some(callback) = error_callback.as_mut() {
                    callback(err);
                } else {
                    error!(error = %err, "input_stream_error");
                }
            },
            None,
        )
        .map_err(|source| DeviceError::BuildInputStream {
            config: Some(config),
            source,
        })
}

/// Plays the mono samples on every channel, and fades out and back in around an
/// underrun.
fn build_output_stream<T>(
    device: &Device,
    config: StreamConfig,
    mut output_consumer: Consumer<f32>,
    mut error_callback: Option<StreamErrorCallback>,
) -> Result<Stream, DeviceError>
where
    T: Sample + SizedSample + FromSample<f32> + Send + 'static,
{
    let output_channels = config.channels as usize;
    let mut last_sample = 0_f32;
    let mut was_underrun = true;
    let mut was_missing = false;

    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &_| {
                debug_assert!(output_channels > 0);

                let total_frames = data.len() / output_channels;
                let available_frames = total_frames.min(output_consumer.slots());

                if was_missing && available_frames == 0 {
                    // shortcut for when the fade already occurred & we are playing silence
                    data.fill(T::from_sample(0_f32));
                    return;
                }

                let mut frames = data.chunks_mut(output_channels);

                let mut pulled = 0;
                if available_frames > 0 {
                    match output_consumer.read_chunk(available_frames) {
                        Ok(chunk) => {
                            let mut samples = chunk.into_iter();

                            // Fade-in on recovery: a Hann ramp over the first samples
                            // smooths the discontinuity after an underrun.
                            let ramp_in_len = if was_underrun {
                                TRANSITION_LENGTH.min(available_frames)
                            } else {
                                0
                            };

                            for i in 0..ramp_in_len {
                                let Some(frame) = frames.next() else {
                                    break;
                                };
                                let Some(sample_f32) = samples.next() else {
                                    break;
                                };

                                let g = hann_fade_in(i, ramp_in_len);
                                let out = sample_f32 * g;

                                last_sample = sample_f32;
                                frame.fill(T::from_sample(out));
                                pulled += 1;
                            }

                            if ramp_in_len > 0 {
                                was_underrun = false;
                                was_missing = false;
                            }

                            // The samples come first, or `zip` would take a frame that
                            // no sample is left for.
                            for (sample_f32, frame) in samples.zip(frames.by_ref()) {
                                last_sample = sample_f32;
                                frame.fill(T::from_sample(sample_f32));
                                pulled += 1;
                            }
                        }
                        Err(ChunkError::TooFewSlots(_)) => {
                            // Shouldn't happen since we min() with slots(), but if it does:
                            pulled = 0;
                        }
                    }
                }

                let missing = total_frames.saturating_sub(pulled);
                if missing > 0 {
                    was_underrun = true;
                    was_missing = true;

                    let fade_len = TRANSITION_LENGTH.min(missing);

                    for i in 0..fade_len {
                        let Some(frame) = frames.next() else {
                            break;
                        };
                        let g = hann_fade_out(i, fade_len);
                        frame.fill(T::from_sample(last_sample * g));
                    }

                    for frame in frames {
                        frame.fill(T::from_sample(0.0));
                    }

                    last_sample = 0.0;
                }
            },
            move |err| {
                if let Some(callback) = error_callback.as_mut() {
                    callback(err);
                } else {
                    error!(error = %err, "output_stream_error");
                }
            },
            None,
        )
        .map_err(|source| DeviceError::BuildOutputStream {
            config: Some(config),
            source,
        })
}
