use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use telepathy_audio::devices::{
    AudioDeviceInfo, AudioDeviceList, AudioHost, DeviceDirection, DeviceError,
};
use telepathy_audio::io::StreamErrorCallback;
use telepathy_audio::processor::{AudioInput, AudioOutput};
use telepathy_audio::{Error, FRAME_SIZE};

const SAMPLE_RATE: u32 = 48_000;
const USB_SAMPLE_RATE: u32 = 24_000;
const FRAME_STEP: f32 = 1.0 / 4096.0;
const CAPTURE_CAPACITY: usize = 512;
const DEFAULT_ID: &str = "mock";
const USB_ID: &str = "usb";
const PROBE_ID: &str = "probe";
const PROBE: [i16; FRAME_SIZE] = probe_frame();

/// Capture devices produce distinguishable signals at different sample rates.
#[derive(Debug, Clone)]
pub struct TestAudioHost {
    input_counter: Arc<AtomicUsize>,
    output_capture: FrameCapture,
}

impl AudioHost for TestAudioHost {
    type InputStream = ();
    type OutputStream = ();

    fn list_all_devices(&self) -> Result<AudioDeviceList, DeviceError> {
        let device = |id: &str, name: &str| AudioDeviceInfo {
            id: id.to_string(),
            name: name.to_string(),
        };
        Ok(AudioDeviceList {
            input_devices: vec![
                device(DEFAULT_ID, "Built-in Microphone"),
                device(USB_ID, "USB Microphone"),
                device(PROBE_ID, "Codec Probe"),
            ],
            output_devices: vec![
                device(DEFAULT_ID, "Built-in Speakers"),
                device(USB_ID, "USB Headphones"),
            ],
        })
    }

    fn input_sample_rate(&self, device_id: Option<&str>) -> Result<u32, DeviceError> {
        let (_, rate) = select_device(DeviceDirection::Input, device_id)?;
        Ok(rate)
    }

    fn open_input(
        &self,
        device_id: Option<&str>,
        _: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioInput + Send + 'static, u32, Self::InputStream), DeviceError> {
        let (device, sample_rate) = select_device(DeviceDirection::Input, device_id)?;
        let input = SequencedInput {
            counter: self.input_counter.clone(),
            sample_rate,
            device,
        };
        Ok((input, sample_rate, ()))
    }

    fn open_output(
        &self,
        device_id: Option<&str>,
        _: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioOutput + Send + 'static, u32, Self::OutputStream), DeviceError> {
        let (device_id, sample_rate) = select_device(DeviceDirection::Output, device_id)?;
        Ok((
            CapturingOutput {
                capture: self.output_capture.clone(),
                device_id,
            },
            sample_rate,
            (),
        ))
    }
}

#[derive(Debug, Clone)]
pub struct FrameCapture {
    frames: Arc<Mutex<VecDeque<PlayedFrame>>>,
}

impl FrameCapture {
    fn record(&self, frame: PlayedFrame) {
        let mut frames = self.frames.lock().unwrap();
        if frames.len() == CAPTURE_CAPACITY {
            frames.pop_front();
        }
        frames.push_back(frame);
    }

    pub fn drain(&self) -> CapturedFrames {
        let mut frames = self.frames.lock().unwrap();
        let mut capture = CapturedFrames {
            indices: Vec::with_capacity(frames.len()),
            output_device_ids: Vec::with_capacity(frames.len()),
            probe_errors: Vec::with_capacity(frames.len()),
        };
        for frame in frames.drain(..) {
            capture.indices.push(frame.index);
            capture.output_device_ids.push(frame.device);
            capture.probe_errors.push(frame.probe_error);
        }
        capture
    }
}

impl Default for FrameCapture {
    fn default() -> Self {
        Self {
            frames: Arc::new(Mutex::new(VecDeque::with_capacity(CAPTURE_CAPACITY))),
        }
    }
}

#[derive(Debug)]
struct PlayedFrame {
    index: i32,
    device: &'static str,
    probe_error: u32,
}

#[derive(serde::Serialize)]
pub struct CapturedFrames {
    indices: Vec<i32>,
    output_device_ids: Vec<&'static str>,
    probe_errors: Vec<u32>,
}

#[derive(Debug, Clone)]
struct SequencedInput {
    counter: Arc<AtomicUsize>,
    sample_rate: u32,
    device: &'static str,
}

impl AudioInput for SequencedInput {
    fn read_into(&mut self, samples: &mut [f32]) -> Result<usize, Error> {
        let frame_seconds = samples.len() as f64 / f64::from(self.sample_rate);
        if frame_seconds > 0.0 {
            thread::sleep(Duration::from_secs_f64(frame_seconds));
        }
        if self.device == PROBE_ID {
            for (sample, &expected) in samples.iter_mut().zip(&PROBE) {
                *sample = f32::from(expected) / f32::from(i16::MAX);
            }
        } else {
            let index = self.counter.fetch_add(1, Ordering::Relaxed);
            let step = if self.device == USB_ID {
                -FRAME_STEP
            } else {
                FRAME_STEP
            };
            samples.fill(index as f32 * step);
        }
        Ok(samples.len())
    }
}

#[derive(Debug, Clone)]
struct CapturingOutput {
    capture: FrameCapture,
    device_id: &'static str,
}

impl AudioOutput for CapturingOutput {
    fn is_full(&self) -> bool {
        false
    }

    fn write_samples(&mut self, samples: &[f32]) -> Result<usize, Error> {
        if let Some(sample) = samples.first() {
            let index = (sample / FRAME_STEP).round() as i32;
            let error: u32 = samples
                .iter()
                .zip(&PROBE)
                .map(|(sample, &expected)| {
                    let played = (sample * f32::from(i16::MAX)).round() as i16;
                    u32::from(played.abs_diff(expected))
                })
                .sum();
            self.capture.record(PlayedFrame {
                index,
                device: self.device_id,
                probe_error: error / samples.len() as u32,
            });
        }
        Ok(0)
    }
}

pub fn host() -> (TestAudioHost, FrameCapture) {
    let capture = FrameCapture::default();
    let host = TestAudioHost {
        input_counter: Arc::new(AtomicUsize::new(1)),
        output_capture: capture.clone(),
    };
    (host, capture)
}

// A repeating broadband signal makes compression audible in every frame,
// regardless of packet timing or which frames were lost.
const fn probe_frame() -> [i16; FRAME_SIZE] {
    let mut samples = [0; FRAME_SIZE];
    let mut state = 35_u32;
    let mut i = 0;
    while i < FRAME_SIZE {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        samples[i] = (state >> 17) as i16 - 16_384;
        i += 1;
    }
    samples
}

fn select_device(
    direction: DeviceDirection,
    id: Option<&str>,
) -> Result<(&'static str, u32), DeviceError> {
    match id {
        None | Some(DEFAULT_ID) => Ok((DEFAULT_ID, SAMPLE_RATE)),
        Some(USB_ID) => Ok((USB_ID, USB_SAMPLE_RATE)),
        Some(PROBE_ID) if direction == DeviceDirection::Input => Ok((PROBE_ID, SAMPLE_RATE)),
        Some(id) => Err(DeviceError::DeviceNotFound {
            direction,
            id: id.to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use telepathy_audio::devices::AudioHost;

    #[test]
    fn input_numbers_each_frame_and_takes_the_time_the_frame_lasts() {
        let (host, _) = host();
        let (mut input, _, ()) = host.open_input(None, None).unwrap();
        // 480 samples last 10 ms at 48 kHz.
        let mut frame = [0.0_f32; 480];
        let started = Instant::now();

        for index in 1..=3_u16 {
            assert_eq!(input.read_into(&mut frame).unwrap(), 480);
            let expected = f32::from(index) / 4096.0;
            assert!(
                frame.iter().all(|sample| *sample == expected),
                "frame {index} starts with {}",
                frame[0]
            );
        }

        assert!(started.elapsed() >= Duration::from_millis(30));
    }

    #[test]
    fn frames_of_the_host_come_back_as_their_index() {
        let (host, capture) = host();
        let (mut input, input_rate, ()) = host.open_input(None, None).unwrap();
        let (mut output, output_rate, ()) = host.open_output(None, None).unwrap();
        assert_eq!((input_rate, output_rate), (48_000, 48_000));
        assert!(!output.is_full());

        let mut frame = [0.0_f32; 48];
        for _ in 0..4 {
            input.read_into(&mut frame).unwrap();
            output.write_samples(&frame).unwrap();
        }

        let played = capture.drain();
        assert_eq!(played.indices, [1, 2, 3, 4]);
        assert_eq!(played.output_device_ids, [DEFAULT_ID; 4]);
    }

    #[test]
    fn capture_decodes_samples_and_drains_atomically() {
        let (host, capture) = host();
        let (mut output, _, ()) = host.open_output(None, None).unwrap();
        output.write_samples(&[3.0 * FRAME_STEP]).unwrap();

        let played = capture.drain();
        assert_eq!(played.indices, [3]);
        assert_eq!(played.output_device_ids, [DEFAULT_ID]);
        assert!(capture.drain().indices.is_empty());
    }

    #[test]
    fn capture_discards_oldest_index_at_capacity() {
        let (host, capture) = host();
        let (mut output, _, ()) = host.open_output(None, None).unwrap();
        for index in 1..=CAPTURE_CAPACITY + 1 {
            output.write_samples(&[index as f32 * FRAME_STEP]).unwrap();
        }

        let CapturedFrames {
            indices,
            output_device_ids: devices,
            ..
        } = capture.drain();
        assert_eq!(indices.len(), CAPTURE_CAPACITY);
        assert_eq!(indices.first(), Some(&2));
        assert_eq!(indices.last(), Some(&((CAPTURE_CAPACITY + 1) as i32)));
        assert_eq!(devices, vec![DEFAULT_ID; CAPTURE_CAPACITY]);
    }
}
