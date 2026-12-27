//! The processing loops of input and output streams. They block, so each one
//! needs its own thread.

use crate::constants::MINIMUM_SILENCE_LENGTH;
use crate::error::{ChannelError, Error};
use crate::internal::NETWORK_FRAME;
use crate::internal::processing::*;
use crate::internal::state::{InputProcessorState, OutputProcessorState};
use crate::internal::traits::{AudioInput, AudioOutput};
use crate::internal::utils::resampler_factory;
use crate::io::ProcessorEnd;
use crate::io::traits::{AudioDataSink, AudioDataSource, ClosedOrFailed};
use crate::sea::decoder::SeaDecoder;
use crate::sea::encoder::SeaEncoder;
use audioadapter_buffers::direct::InterleavedSlice;
use bytes::{Bytes, BytesMut};
use nnnoiseless::{DenoiseState, FRAME_SIZE};
use rubato::{FixedSync, Resampler};
use tracing::warn;

/// Largest captured sample magnitude that is passed on, 24 dB above full scale.
const MAX_CAPTURED_SAMPLE: f32 = 16.0;

/// Replaces NaN with silence and limits extreme samples. The resampler panics
/// when its FFT produces a NaN, and it does so for a NaN, an infinity or a value
/// large enough to overflow.
fn bound_captured_samples(samples: &mut [f32]) {
    for sample in samples {
        *sample = if sample.is_nan() {
            0.0
        } else {
            sample.clamp(-MAX_CAPTURED_SAMPLE, MAX_CAPTURED_SAMPLE)
        };
    }
}

/// Processes captured audio and sends it to `sink` until the input ends or the
/// sink closes. A `denoiser` needs an `output_rate` of 48 kHz.
pub fn input_processor<I: AudioInput>(
    mut input: I,
    sink: &impl AudioDataSink,
    input_rate: usize,
    output_rate: usize,
    mut denoiser: Option<Box<DenoiseState>>,
    state: InputProcessorState,
    mut encoder_option: Option<SeaEncoder>,
) -> Result<ProcessorEnd, Error> {
    let max_i16_f32 = i16::MAX as f32;

    let mut out_buf = [0_f32; FRAME_SIZE];
    let mut int_buffer = [0; FRAME_SIZE];

    let mut resampler =
        resampler_factory(input_rate, output_rate, 1, FRAME_SIZE, FixedSync::Output)?;
    let input_buffer_size = resampler
        .as_ref()
        .map(|r| r.input_frames_max())
        .unwrap_or(FRAME_SIZE);

    // the input for the resampler
    let mut pre_buf = vec![0_f32; input_buffer_size];
    // the output for the resampler
    let mut post_buf = vec![0_f32; FRAME_SIZE];

    let mut position = 0;
    let mut silence_length = 0_u16;

    loop {
        let in_len = resampler
            .as_ref()
            .map(|r| r.input_frames_next())
            .unwrap_or(FRAME_SIZE);
        // The resampler asks for no input when it already holds enough for the
        // next frame, so only a read that asked for samples can report the end
        // of the stream.
        if position < in_len {
            let read = input.read_into(&mut pre_buf[position..in_len])?;
            if read == 0 {
                return Ok(ProcessorEnd::DeviceEnded);
            }
            position += read;
        }

        if state.is_muted() {
            position = 0;
            silence_length = 0;
            // Discards what was captured before the unmute, and makes the next
            // request ask for input so a muted stream keeps reading.
            if let Some(resampler) = &mut resampler {
                resampler.reset();
            }
            continue;
        }
        if position < in_len {
            continue;
        }
        position = 0;

        let (target_buffer, len) = if let Some(resampler) = &mut resampler {
            bound_captured_samples(&mut pre_buf[..in_len]);
            let input_adapter = InterleavedSlice::new(&pre_buf, 1, in_len)?;
            let mut output_adapter = InterleavedSlice::new_mut(&mut post_buf, 1, FRAME_SIZE)?;
            let processed =
                resampler.process_into_buffer(&input_adapter, &mut output_adapter, None)?;
            (&mut post_buf, processed.1)
        } else {
            (&mut pre_buf, FRAME_SIZE)
        };

        // TODO may no longer be needed
        // the first frame may be smaller than frame_size
        if len != FRAME_SIZE {
            warn!(len, "base_resampler_frame_size_mismatch");
            continue;
        }

        scale_to_i16_range(
            &mut target_buffer[..len],
            max_i16_f32 * state.input_volume(),
        );

        if let Some(ref mut denoiser) = denoiser {
            denoiser.process_frame(&mut out_buf, &target_buffer[..len]);
        } else {
            out_buf = target_buffer[..len].try_into()?;
        };

        let rms = calculate_rms(&out_buf);
        state.send_rms(rms);

        if rms < state.rms_threshold() {
            if silence_length < MINIMUM_SILENCE_LENGTH {
                silence_length += 1; // short silences are ignored
            } else {
                continue; // long ones are dropped
            }
        } else {
            silence_length = 0;
        }

        f32_to_i16(&out_buf, &mut int_buffer);

        let frame = if let Some(encoder) = &mut encoder_option {
            let mut encoded = BytesMut::new();
            encoder.encode_frame(int_buffer, &mut encoded)?;
            encoded.freeze()
        } else {
            Bytes::copy_from_slice(unsafe {
                std::slice::from_raw_parts(int_buffer.as_ptr() as *const u8, NETWORK_FRAME)
            })
        };

        match sink.send(frame) {
            Ok(()) => (),
            Err(ClosedOrFailed::Closed) => return Ok(ProcessorEnd::ChannelClosed),
            Err(ClosedOrFailed::Failed(error)) => {
                return Err(Error::Channel(ChannelError::DataSinkFailed(error)));
            }
        }
    }
}

/// Plays frames from `source` until it closes. Frames are dropped while deafened,
/// and count as loss when they are malformed or `output` is full.
pub fn output_processor<O: AudioOutput>(
    source: &impl AudioDataSource,
    mut output: O,
    input_rate: usize,
    output_rate: usize,
    state: OutputProcessorState,
    mut decoder_option: Option<SeaDecoder>,
) -> Result<ProcessorEnd, Error> {
    let scale = 1_f32 / i16::MAX as f32;

    let mut resampler_option =
        resampler_factory(input_rate, output_rate, 1, FRAME_SIZE, FixedSync::Input)?;
    let output_buffer_size = resampler_option
        .as_ref()
        .map(|r| r.output_frames_max())
        .unwrap_or(FRAME_SIZE);

    let mut decoded_buf = [0_i16; FRAME_SIZE];
    // The input for the resampler
    let mut pre_buf = [0_f32; FRAME_SIZE];
    // The output for the resampler
    let mut post_buf = vec![0_f32; output_buffer_size];
    let mut malformed_frames = 0_usize;

    loop {
        let buffer = match source.recv() {
            Ok(b) => b,
            Err(ClosedOrFailed::Closed) => break,
            Err(ClosedOrFailed::Failed(error)) => {
                return Err(Error::Channel(ChannelError::DataSourceFailed(error)));
            }
        };

        if state.is_deafened() {
            continue;
        }
        if output.is_full() {
            state.send_loss(FRAME_SIZE);
            continue;
        }

        let is_well_formed = if let Some(decoder) = &mut decoder_option {
            decoder.decode_frame(&buffer, &mut decoded_buf).is_ok()
        } else {
            for (dst, src) in decoded_buf.iter_mut().zip(buffer.as_chunks::<2>().0) {
                *dst = i16::from_ne_bytes(*src);
            }
            buffer.len() == NETWORK_FRAME
        };
        if !is_well_formed {
            // Frames arrive about 100 times a second, so only the first one is
            // logged here and the total follows when the source closes.
            if malformed_frames == 0 {
                warn!(len = buffer.len(), "output_frame_malformed");
            }
            malformed_frames += 1;
            state.send_loss(FRAME_SIZE);
            continue;
        }

        i16_to_f32(&decoded_buf, &mut pre_buf, scale * state.output_volume());
        state.send_rms(calculate_rms(&pre_buf));
        let float_samples = if let Some(resampler) = &mut resampler_option {
            let input_adapter = InterleavedSlice::new(&pre_buf, 1, FRAME_SIZE)?;
            let mut output_adapter =
                InterleavedSlice::new_mut(&mut post_buf, 1, output_buffer_size)?;
            let processed =
                resampler.process_into_buffer(&input_adapter, &mut output_adapter, None)?;
            &post_buf[..processed.1]
        } else {
            &pre_buf
        };

        let lost = output.write_samples(float_samples)?;
        if lost > 0 {
            state.send_loss(lost);
        }
    }

    if malformed_frames > 0 {
        warn!(malformed_frames, "output_frames_malformed_total");
    }
    Ok(ProcessorEnd::ChannelClosed)
}
