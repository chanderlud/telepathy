use super::source::AudioFrameSource;
use crate::error::{ChannelError, Error};
use crate::internal::processing::multiply;
use crate::internal::utils::resampler_factory;
use atomic_float::AtomicF32;
use audioadapter_buffers::direct::InterleavedSlice;
use nnnoiseless::FRAME_SIZE;
use rubato::{FixedSync, Resampler};
use std::sync::Arc;
#[cfg(not(target_family = "wasm"))]
use std::sync::Condvar;
#[cfg(not(target_family = "wasm"))]
use std::sync::Mutex as SyncMutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;
#[cfg(target_family = "wasm")]
use wasm_sync::{Condvar, Mutex as SyncMutex};

/// How long the writer waits before it looks at the ring again on its own.
const WRITE_WAIT_BOUND: Duration = Duration::from_millis(50);

/// Writes to a ring that the stream callback drains, and waits for room instead
/// of dropping samples.
pub(super) struct BlockingRingBufferOutput {
    producer: rtrb::Producer<f32>,
    notify: Arc<Condvar>,
    /// Holds no data. The condvar needs a mutex to wait on.
    mutex: SyncMutex<()>,
    /// Ends the wait for room, because a canceled stream stops draining the ring.
    canceled: Arc<AtomicBool>,
}

impl BlockingRingBufferOutput {
    pub(super) fn new(
        producer: rtrb::Producer<f32>,
        notify: Arc<Condvar>,
        canceled: Arc<AtomicBool>,
    ) -> Self {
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

pub(super) fn processor<S: AudioFrameSource>(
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
