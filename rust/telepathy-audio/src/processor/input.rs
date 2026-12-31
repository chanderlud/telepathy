use super::{AudioInput, NETWORK_FRAME};
use crate::dsp::{calculate_rms, f32_to_i16, resampler_factory, scale_to_i16_range};
use crate::error::{ChannelError, Error};
use crate::io::ProcessorEnd;
use crate::io::traits::{AudioDataSink, ClosedOrFailed};
use crate::sea::encoder::SeaEncoder;
use atomic_float::AtomicF32;
use audioadapter_buffers::direct::InterleavedSlice;
use bytes::{Bytes, BytesMut};
use nnnoiseless::{DenoiseState, FRAME_SIZE};
use rubato::{FixedSync, Resampler};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use tracing::warn;

/// Consecutive silent frames that are still sent before silence is dropped. They
/// last 400 ms at 48 kHz, so that pauses inside speech are not cut.
pub const MINIMUM_SILENCE_LENGTH: u16 = 40;

/// Largest captured sample magnitude that is passed on, 24 dB above full scale.
const MAX_CAPTURED_SAMPLE: f32 = 16.0;

/// Settings and level of an input stream, which its owner can change and read
/// while it runs.
pub struct InputProcessorState {
    pub(crate) input_volume: Arc<AtomicF32>,
    pub(crate) rms_threshold: Arc<AtomicF32>,
    pub(crate) muted: Arc<AtomicBool>,
    pub(crate) rms_sender: Arc<AtomicF32>,
}

impl InputProcessorState {
    pub fn new(
        input_volume: &Arc<AtomicF32>,
        rms_threshold: &Arc<AtomicF32>,
        muted: &Arc<AtomicBool>,
        rms_sender: Arc<AtomicF32>,
    ) -> Self {
        Self {
            input_volume: input_volume.clone(),
            rms_threshold: rms_threshold.clone(),
            muted: muted.clone(),
            rms_sender,
        }
    }

    pub(crate) fn input_volume(&self) -> f32 {
        self.input_volume.load(Relaxed)
    }

    pub(crate) fn rms_threshold(&self) -> f32 {
        self.rms_threshold.load(Relaxed)
    }

    pub(crate) fn is_muted(&self) -> bool {
        self.muted.load(Relaxed)
    }

    /// Keeps the highest level until the reader resets it.
    pub(crate) fn send_rms(&self, rms: f32) {
        self.rms_sender.fetch_max(rms, Relaxed);
    }
}

impl Default for InputProcessorState {
    fn default() -> Self {
        Self {
            input_volume: Arc::new(AtomicF32::new(1.0)),
            rms_threshold: Arc::new(AtomicF32::new(1.0)),
            muted: Default::default(),
            rms_sender: Default::default(),
        }
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq(a: f32, b: f32) {
        assert!((a - b).abs() <= f32::EPSILON * 4.0);
    }

    #[test]
    fn input_state_default_volume_is_one() {
        let state = InputProcessorState::default();
        approx_eq(state.input_volume(), 1.0);
    }

    #[test]
    fn input_state_default_not_muted() {
        let state = InputProcessorState::default();
        assert!(!state.is_muted());
    }

    #[test]
    fn input_state_default_rms_threshold_is_one() {
        let state = InputProcessorState::default();
        approx_eq(state.rms_threshold(), 1.0);
    }

    #[test]
    fn input_state_volume_reflects_atomic() {
        let input_volume = Arc::new(AtomicF32::new(1.0));
        let rms_threshold = Arc::new(AtomicF32::new(1.0));
        let muted = Arc::new(AtomicBool::new(false));
        let rms_sender = Arc::new(AtomicF32::new(0.0));
        let state = InputProcessorState::new(&input_volume, &rms_threshold, &muted, rms_sender);

        input_volume.store(0.42, Relaxed);
        approx_eq(state.input_volume(), 0.42);
    }

    #[test]
    fn input_state_mute_reflects_atomic() {
        let input_volume = Arc::new(AtomicF32::new(1.0));
        let rms_threshold = Arc::new(AtomicF32::new(1.0));
        let muted = Arc::new(AtomicBool::new(false));
        let rms_sender = Arc::new(AtomicF32::new(0.0));
        let state = InputProcessorState::new(&input_volume, &rms_threshold, &muted, rms_sender);

        muted.store(true, Relaxed);
        assert!(state.is_muted());
    }

    #[test]
    fn input_state_rms_threshold_reflects_atomic() {
        let input_volume = Arc::new(AtomicF32::new(1.0));
        let rms_threshold = Arc::new(AtomicF32::new(1.0));
        let muted = Arc::new(AtomicBool::new(false));
        let rms_sender = Arc::new(AtomicF32::new(0.0));
        let state = InputProcessorState::new(&input_volume, &rms_threshold, &muted, rms_sender);

        rms_threshold.store(0.27, Relaxed);
        approx_eq(state.rms_threshold(), 0.27);
    }

    #[test]
    fn input_state_send_rms_uses_max() {
        let input_volume = Arc::new(AtomicF32::new(1.0));
        let rms_threshold = Arc::new(AtomicF32::new(1.0));
        let muted = Arc::new(AtomicBool::new(false));
        let rms_sender = Arc::new(AtomicF32::new(0.0));
        let state =
            InputProcessorState::new(&input_volume, &rms_threshold, &muted, rms_sender.clone());

        state.send_rms(0.3);
        state.send_rms(0.1);

        approx_eq(rms_sender.load(Relaxed), 0.3);
    }

    #[test]
    fn input_state_send_rms_updates_upward() {
        let input_volume = Arc::new(AtomicF32::new(1.0));
        let rms_threshold = Arc::new(AtomicF32::new(1.0));
        let muted = Arc::new(AtomicBool::new(false));
        let rms_sender = Arc::new(AtomicF32::new(0.0));
        let state =
            InputProcessorState::new(&input_volume, &rms_threshold, &muted, rms_sender.clone());

        state.send_rms(0.1);
        state.send_rms(0.9);

        approx_eq(rms_sender.load(Relaxed), 0.9);
    }
}
