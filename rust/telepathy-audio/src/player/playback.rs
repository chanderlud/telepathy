use super::processor::{BlockingRingBufferOutput, processor};
use super::source::AudioFrameSource;
use super::task::spawn_cpu_task;
use crate::error::{Error, StreamDirection, StreamError, TaskError, is_stream_diagnostic};
use crate::internal::traits::ring_frames;
use atomic_float::AtomicF32;
use cpal::traits::{DeviceTrait, StreamTrait};
use rtrb::RingBuffer;
use std::sync::Arc;
#[cfg(not(target_family = "wasm"))]
use std::sync::Condvar;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;
use tokio::select;
use tokio::sync::{Notify, oneshot};
use tracing::{debug, error, warn};
#[cfg(target_family = "wasm")]
use wasm_sync::Condvar;

/// Frames in the fade that hides the click when playback is canceled.
pub(super) const FADE_FRAMES: usize = 60;

/// Reaches zero on the last faded frame, so that the silence after it starts
/// without a click.
pub(super) fn fade_gain(frame: usize) -> f32 {
    (1_f32 - (frame + 1) as f32 / FADE_FRAMES as f32).max(0_f32)
}

/// Reports through `init_tx` whether playback started, then returns when it has
/// ended.
pub(super) async fn play_sound_with_device(
    source: Box<dyn AudioFrameSource + Send>,
    cancel: Arc<Notify>,
    output_device: cpal::Device,
    output_config: cpal::SupportedStreamConfig,
    output_volume: Arc<AtomicF32>,
    init_tx: oneshot::Sender<Result<(), Error>>,
) -> Result<(), Error> {
    let init_result: Result<_, Error> = async {
        let output_rate = output_config.sample_rate() as usize;

        let processor_canceled = Arc::new(AtomicBool::new(false));
        let processor_finished = Arc::new(AtomicBool::new(false));

        let output_channels = output_config.channels() as usize;
        let (processor_producer, stream_consumer) =
            RingBuffer::<f32>::new(ring_frames(output_config.sample_rate()) * output_channels);
        let space_available = Arc::new(Condvar::new());
        let processor_output = BlockingRingBufferOutput::new(
            processor_producer,
            space_available.clone(),
            processor_canceled.clone(),
        );

        let output_finished = Arc::new(Notify::new());
        let output_finished_clone = output_finished.clone();
        let mut last_samples = vec![0_f32; output_channels];
        // A counter used for fading out the last samples when the sound is canceled
        let mut i = 0;

        let processor_canceled_for_stream = processor_canceled.clone();
        let processor_finished_for_stream = processor_finished.clone();
        let space_available_for_stream = space_available.clone();

        let processor_canceled_on_error = processor_canceled.clone();
        let output_finished_on_error = output_finished.clone();
        let space_available_on_error = space_available.clone();

        let mut stream_consumer = stream_consumer;
        #[cfg(target_os = "ios")]
        let session_change = crate::devices::lock_session_change();
        let output_stream = output_device
            .build_output_stream(
                output_config.into(),
                move |output: &mut [f32], _| {
                    let mut canceled = processor_canceled_for_stream.load(Relaxed);
                    let mut made_space = false;
                    for frame in output.chunks_mut(output_channels) {
                        if canceled {
                            if i == FADE_FRAMES {
                                frame.fill(0_f32);
                                continue;
                            }

                            let gain = fade_gain(i);
                            for (out, sample) in frame.iter_mut().zip(&last_samples) {
                                *out = sample * gain;
                            }
                            i += 1;
                            if i == FADE_FRAMES {
                                output_finished_clone.notify_one();
                            }
                        } else {
                            match stream_consumer.read_chunk(output_channels) {
                                Ok(chunk) => {
                                    for (sample, out) in chunk.into_iter().zip(frame.iter_mut()) {
                                        *out = sample;
                                    }
                                    last_samples.copy_from_slice(frame);
                                    made_space = true;
                                }
                                Err(_) => {
                                    // If the processor has finished and the buffer is empty, begin fading out.
                                    // If the processor is still running, hold the last samples (prevents pops).
                                    if processor_finished_for_stream.load(Relaxed) {
                                        processor_canceled_for_stream.store(true, Relaxed);
                                        canceled = true;
                                    }
                                    frame.copy_from_slice(&last_samples);
                                }
                            }
                        }
                    }
                    // Waking the writer is a system call, so once per callback is enough.
                    if made_space {
                        space_available_for_stream.notify_one();
                    }
                },
                move |err| {
                    if is_stream_diagnostic(&err) {
                        warn!(error = %err, "player_stream_diagnostic");
                        return;
                    }
                    error!("Error in player stream: {}", err);
                    // The device may never run the callback above again, so the fade
                    // cannot be what ends the sound.
                    processor_canceled_on_error.store(true, Relaxed);
                    space_available_on_error.notify_one();
                    output_finished_on_error.notify_one();
                },
                None,
            )
            .map_err(|source| {
                Error::Stream(StreamError::BuildOutputStream {
                    config: Some(output_config),
                    source,
                })
            })?;

        let processor_canceled_for_processor = processor_canceled.clone();
        let processor_finished_for_processor = processor_finished.clone();

        let processor_future = spawn_cpu_task(move || {
            let result = processor(
                source,
                output_volume,
                processor_output,
                output_channels,
                output_rate,
                processor_canceled_for_processor,
            );
            processor_finished_for_processor.store(true, Relaxed);
            result
        });

        output_stream.play().map_err(|source| {
            Error::Stream(StreamError::Play {
                direction: StreamDirection::Output,
                source,
            })
        })?;
        #[cfg(target_os = "ios")]
        drop(session_change);

        Ok((
            output_stream,
            output_finished,
            processor_canceled,
            processor_future,
            space_available,
        ))
    }
    .await;

    let (output_stream, output_finished, processor_canceled, processor_future, space_available) =
        match init_result {
            Ok(state) => {
                let _ = init_tx.send(Ok(()));
                state
            }
            Err(e) => {
                let _ = init_tx.send(Err(e));
                return Err(Error::Task(TaskError::PlaybackInitChannelClosed));
            }
        };

    tokio::pin!(processor_future);

    let mut processor_join: Option<_> = None;

    select! {
        _ = cancel.notified() => {
            debug!("reached cancel sound branch");
            // Starts the fade and wakes the processor if it is waiting for room.
            processor_canceled.store(true, Relaxed);
            space_available.notify_one();
        }
        result = &mut processor_future => {
            debug!("processor finished: {:?}", result);
            processor_join = Some(result);
        }
    }

    output_finished.notified().await;
    // The device may still have the end of the fade in its buffer.
    cfg_if::cfg_if! {
        if #[cfg(target_family = "wasm")] {
            wasmtimer::tokio::sleep(Duration::from_secs(1)).await;
        } else {
             tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    drop(output_stream);
    debug!("starting to tear down player stack");
    match processor_join {
        Some(result) => result?,
        None => processor_future.await?,
    };
    debug!("finished tearing down player stack");
    Ok(())
}
