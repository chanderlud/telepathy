use super::{assert_samples_close, make_i16_wav};
use crate::error::Error;
use crate::format::AudioFormat;
use crate::player::processor::{BlockingRingBufferOutput, processor};
use crate::player::source::{AudioFrameSource, open_frame_source};
use crate::player::wav::SampleConversion;
use atomic_float::AtomicF32;
use rtrb::RingBuffer;
use std::sync::Arc;
#[cfg(not(target_family = "wasm"))]
use std::sync::Condvar;
use std::sync::atomic::AtomicBool;
#[cfg(target_family = "wasm")]
use wasm_sync::Condvar;

struct TestFrameSource {
    format: AudioFormat,
    total_frames: usize,
    data: Vec<f32>,
    yielded: bool,
}

impl AudioFrameSource for TestFrameSource {
    fn next_frame(&mut self, output: &mut [f32]) -> Result<Option<usize>, Error> {
        if self.yielded {
            return Ok(None);
        }

        output.fill(0.0);
        output[..self.data.len()].copy_from_slice(&self.data);
        self.yielded = true;
        Ok(Some(self.total_frames))
    }

    fn total_frame_count(&self) -> usize {
        self.total_frames
    }

    fn format(&self) -> AudioFormat {
        self.format
    }
}

#[test]
fn test_processor_preserves_interleaved_stereo_frames() {
    let source = TestFrameSource {
        format: AudioFormat::new(2, 48_000).unwrap(),
        total_frames: 4,
        data: vec![0.1, 0.9, 0.2, 0.8, 0.3, 0.7, 0.4, 0.6],
        yielded: false,
    };
    let (producer, mut consumer) = RingBuffer::<f32>::new(32);
    let canceled = Arc::new(AtomicBool::new(false));
    let output =
        BlockingRingBufferOutput::new(producer, Arc::new(Condvar::new()), canceled.clone());

    processor(
        source,
        Arc::new(AtomicF32::new(1.0)),
        output,
        2,
        48_000,
        canceled,
    )
    .unwrap();

    let samples: Vec<f32> = consumer.read_chunk(8).unwrap().into_iter().collect();
    let expected_frames = [[0.0, 0.0], [0.2, 0.8], [0.3, 0.7], [0.4, 0.6]];

    for (frame, expected) in samples.chunks_exact(2).zip(expected_frames.iter()) {
        assert_samples_close(frame, expected);
    }
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn processor_plays_every_channel_at_the_rate_limits() {
    const CHANNELS: usize = 8;
    const OUTPUT_RATE: usize = 48_000;
    const FRAMES: usize = 1_200;

    for input_rate in [8_000, 192_000] {
        let samples: Vec<i16> = (0..FRAMES)
            .flat_map(|_| (1..=CHANNELS as i16).map(|channel| channel * 1_000))
            .collect();
        let source = open_frame_source(make_i16_wav(8, input_rate, &samples)).unwrap();
        let (producer, mut consumer) = RingBuffer::<f32>::new(128 * 1024);
        let canceled = Arc::new(AtomicBool::new(false));
        let output =
            BlockingRingBufferOutput::new(producer, Arc::new(Condvar::new()), canceled.clone());

        processor(
            source,
            Arc::new(AtomicF32::new(1.0)),
            output,
            CHANNELS,
            OUTPUT_RATE,
            canceled,
        )
        .unwrap();

        let played: Vec<f32> = consumer
            .read_chunk(consumer.slots())
            .unwrap()
            .into_iter()
            .collect();
        let expected_frames = FRAMES * OUTPUT_RATE / input_rate as usize;
        let played_frames = played.len() / CHANNELS;
        assert!(
            played_frames.abs_diff(expected_frames) <= expected_frames / 10,
            "{input_rate} Hz played {played_frames} frames, expected about {expected_frames}"
        );
        // Away from the fades, each channel still holds its own level.
        let middle = &played[played_frames / 2 * CHANNELS..][..CHANNELS];
        for (index, sample) in middle.iter().enumerate() {
            let expected = f32::from_i16_sample((index as i16 + 1) * 1_000);
            assert!(
                (sample - expected).abs() < 0.01,
                "{input_rate} Hz channel {index}: expected {expected}, got {sample}"
            );
        }
    }
}

/// The levels are constant, so the fades are all that changes them, and a late, missing or
/// short one clicks.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_sound_keeps_its_length_and_its_fades_at_every_rate() {
    const LEVELS: [i16; 2] = [16_384, -8_192];
    let mut failures = Vec::new();
    // The rates of the file and the device, the frames of the file, and the frames that
    // take as long on the device. A chunk holds 480 mono or 240 stereo frames.
    for (input_rate, output_rate, frames, length) in [
        (8_000, 192_000, 37, 888),
        (8_000, 192_000, 9_600, 230_400),
        (192_000, 8_000, 37, 2),
        (192_000, 8_000, 48_000, 2_000),
        (44_100, 48_000, 37, 41),
        (44_100, 48_000, 9_600, 10_449),
        (44_100, 48_000, 10_070, 10_961),
        (48_000, 44_100, 37, 34),
        (48_000, 44_100, 9_610, 8_830),
        (48_000, 48_000, 37, 37),
        (48_000, 48_000, 9_610, 9_610),
    ] {
        for channels in [1, 2] {
            let sound = LEVELS[..channels].repeat(frames);
            let sound = make_i16_wav(channels as u16, input_rate, &sound);
            // Room for more than the sound, or a sound that is too long would wait.
            let (producer, mut consumer) = RingBuffer::<f32>::new(2 * length + 40_000);
            let canceled = Arc::new(AtomicBool::new(false));
            processor(
                open_frame_source(sound).unwrap(),
                Arc::new(AtomicF32::new(1.0)),
                BlockingRingBufferOutput::new(producer, Arc::new(Condvar::new()), canceled.clone()),
                channels,
                output_rate,
                canceled,
            )
            .unwrap();
            let written = consumer.slots();
            let played: Vec<f32> = consumer.read_chunk(written).unwrap().into_iter().collect();

            let name = format!("{frames} x {channels}, {input_rate} to {output_rate} Hz");
            if played.len() != length * channels {
                failures.push(format!("{name}: {} frames", played.len() / channels));
            }
            // The resampler rounds off the edges of a sound. A short one is only checked
            // in its middle, and one of two frames is all edge.
            let (tolerance, first, last) = if input_rate as usize == output_rate {
                (1e-4, 0, length)
            } else if length > 1_000 {
                (0.06, 0, length)
            } else if length > 2 {
                (0.06, length / 2, length / 2 + 1)
            } else {
                (0.06, 0, 0)
            };
            let fade = length as f32 / 100.0;
            let wrong = (first..last).find_map(|index| {
                let gain = (index.min(length - index) as f32 / fade).min(1.0);
                (0..channels).find_map(|channel| {
                    let sample = played.get(index * channels + channel).copied();
                    let expected = LEVELS[channel] as f32 / i16::MAX as f32 * gain;
                    let is_right = sample.is_some_and(|s| (s - expected).abs() < tolerance);
                    (!is_right).then_some((index, channel, sample, expected))
                })
            });
            if let Some((index, channel, sample, expected)) = wrong {
                failures.push(format!(
                    "{name}: {sample:?} at {index} on channel {channel}, not {expected}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
