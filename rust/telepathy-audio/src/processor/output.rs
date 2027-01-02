use super::{AudioOutput, NETWORK_FRAME, PCM_TAG, SEA_TAG};
use crate::dsp::{calculate_rms, i16_to_f32, resampler_factory};
use crate::error::{ChannelError, Error};
use crate::io::{AudioDataSource, ClosedOrFailed, ProcessorEnd};
use crate::sea::decoder::SeaDecoder;
use atomic_float::AtomicF32;
use audioadapter_buffers::direct::InterleavedSlice;
use nnnoiseless::FRAME_SIZE;
use rubato::{FixedSync, Resampler};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use tracing::warn;

/// Settings and statistics of an output stream, which its owner can change and
/// read while it runs.
pub struct OutputProcessorState {
    pub(crate) output_volume: Arc<AtomicF32>,
    pub(crate) rms_sender: Arc<AtomicF32>,
    pub(crate) deafened: Arc<AtomicBool>,
    pub(crate) loss_sender: Arc<AtomicUsize>,
}

impl OutputProcessorState {
    pub fn new(
        output_volume: &Arc<AtomicF32>,
        rms_sender: Arc<AtomicF32>,
        deafened: &Arc<AtomicBool>,
        loss_sender: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            output_volume: output_volume.clone(),
            rms_sender,
            deafened: deafened.clone(),
            loss_sender,
        }
    }

    pub(crate) fn output_volume(&self) -> f32 {
        self.output_volume.load(Relaxed)
    }

    pub(crate) fn is_deafened(&self) -> bool {
        self.deafened.load(Relaxed)
    }

    /// Keeps the highest level until the reader resets it.
    pub(crate) fn send_rms(&self, rms: f32) {
        self.rms_sender.fetch_max(rms, Relaxed);
    }

    /// `loss` is a number of samples.
    pub(crate) fn send_loss(&self, loss: usize) {
        self.loss_sender.fetch_add(loss, Relaxed);
    }
}

impl Default for OutputProcessorState {
    fn default() -> Self {
        Self {
            output_volume: Arc::new(AtomicF32::new(1.0)),
            rms_sender: Arc::new(Default::default()),
            deafened: Arc::new(Default::default()),
            loss_sender: Arc::new(Default::default()),
        }
    }
}

/// The default plays untagged, native-endian PCM.
#[derive(Default)]
pub struct DecodeFrames {
    tagged: bool,
    decoder: Option<SeaDecoder>,
}

impl DecodeFrames {
    pub fn sea(decoder: SeaDecoder) -> Self {
        Self {
            tagged: false,
            decoder: Some(decoder),
        }
    }

    pub fn tagged() -> Self {
        Self {
            tagged: true,
            decoder: None,
        }
    }

    fn decode(
        &mut self,
        frame: &[u8],
        samples: &mut [i16; FRAME_SIZE],
        sample_rate: usize,
    ) -> bool {
        let payload = if self.tagged {
            match frame.split_first() {
                Some((&PCM_TAG, payload)) => {
                    return decode_pcm(payload, samples, i16::from_le_bytes);
                }
                Some((&SEA_TAG, payload)) => payload,
                _ => return false,
            }
        } else if self.decoder.is_none() {
            return decode_pcm(frame, samples, i16::from_ne_bytes);
        } else {
            frame
        };
        if self.decoder.is_none() {
            self.decoder = SeaDecoder::new_tagged(sample_rate as u32).ok();
        }
        self.decoder
            .as_mut()
            .is_some_and(|decoder| decoder.decode_frame(payload, samples).is_ok())
    }
}

fn decode_pcm(
    frame: &[u8],
    samples: &mut [i16; FRAME_SIZE],
    decode: impl Fn([u8; 2]) -> i16,
) -> bool {
    if frame.len() != NETWORK_FRAME {
        return false;
    }
    for (sample, bytes) in samples.iter_mut().zip(frame.as_chunks::<2>().0) {
        *sample = decode(*bytes);
    }
    true
}

/// Plays frames from `source` until it closes. Frames are dropped while deafened,
/// and count as loss when they are malformed or `output` is full.
pub fn process_output<O: AudioOutput>(
    source: &impl AudioDataSource,
    mut output: O,
    input_rate: usize,
    output_rate: usize,
    state: OutputProcessorState,
    mut decoder: DecodeFrames,
) -> Result<ProcessorEnd, Error> {
    let scale = 1_f32 / i16::MAX as f32;

    let mut resampler_option =
        resampler_factory(input_rate, output_rate, 1, FRAME_SIZE, FixedSync::Input)?;
    let output_buffer_size = resampler_option
        .as_ref()
        .map(|r| r.output_frames_max())
        .unwrap_or(0);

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

        if !decoder.decode(&buffer, &mut decoded_buf, input_rate) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq(a: f32, b: f32) {
        assert!((a - b).abs() <= f32::EPSILON * 4.0);
    }

    #[test]
    fn output_state_default_volume_is_one() {
        let state = OutputProcessorState::default();
        approx_eq(state.output_volume(), 1.0);
    }

    #[test]
    fn output_state_default_not_deafened() {
        let state = OutputProcessorState::default();
        assert!(!state.is_deafened());
    }

    #[test]
    fn output_state_volume_reflects_atomic() {
        let output_volume = Arc::new(AtomicF32::new(1.0));
        let rms_sender = Arc::new(AtomicF32::new(0.0));
        let deafened = Arc::new(AtomicBool::new(false));
        let loss_sender = Arc::new(AtomicUsize::new(0));
        let state = OutputProcessorState::new(&output_volume, rms_sender, &deafened, loss_sender);

        output_volume.store(0.63, Relaxed);
        approx_eq(state.output_volume(), 0.63);
    }

    #[test]
    fn output_state_deafen_reflects_atomic() {
        let output_volume = Arc::new(AtomicF32::new(1.0));
        let rms_sender = Arc::new(AtomicF32::new(0.0));
        let deafened = Arc::new(AtomicBool::new(false));
        let loss_sender = Arc::new(AtomicUsize::new(0));
        let state = OutputProcessorState::new(&output_volume, rms_sender, &deafened, loss_sender);

        deafened.store(true, Relaxed);
        assert!(state.is_deafened());
    }

    #[test]
    fn output_state_send_rms_uses_max() {
        let output_volume = Arc::new(AtomicF32::new(1.0));
        let rms_sender = Arc::new(AtomicF32::new(0.0));
        let deafened = Arc::new(AtomicBool::new(false));
        let loss_sender = Arc::new(AtomicUsize::new(0));
        let state =
            OutputProcessorState::new(&output_volume, rms_sender.clone(), &deafened, loss_sender);

        state.send_rms(0.4);
        state.send_rms(0.2);

        approx_eq(rms_sender.load(Relaxed), 0.4);
    }

    #[test]
    fn output_state_send_loss_accumulates() {
        let output_volume = Arc::new(AtomicF32::new(1.0));
        let rms_sender = Arc::new(AtomicF32::new(0.0));
        let deafened = Arc::new(AtomicBool::new(false));
        let loss_sender = Arc::new(AtomicUsize::new(0));
        let state =
            OutputProcessorState::new(&output_volume, rms_sender, &deafened, loss_sender.clone());

        state.send_loss(3);
        state.send_loss(3);

        assert_eq!(loss_sender.load(Relaxed), 6);
    }
}
