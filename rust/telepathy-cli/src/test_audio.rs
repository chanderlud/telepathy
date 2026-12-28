use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use telepathy_audio::Error;
use telepathy_audio::devices::{
    AudioDeviceList, AudioHost, DeviceDirection, DeviceError, MockAudioHost,
};
use telepathy_audio::internal::traits::{AudioInput, AudioOutput};
use telepathy_audio::io::StreamErrorCallback;

const SAMPLE_RATE: u32 = 48_000;
const FRAME_STEP: f32 = 1.0 / 4096.0;
const CAPTURE_CAPACITY: usize = 512;

/// Opens the devices it lists and no other, as a host with real devices does, so that
/// the device a command chose shows.
#[derive(Debug, Clone)]
pub(super) struct TestAudioHost(MockAudioHost<SequencedInput, CapturingOutput>);

impl TestAudioHost {
    fn listed(&self, direction: DeviceDirection, id: Option<&str>) -> Result<(), DeviceError> {
        let Some(id) = id else {
            return Ok(());
        };
        let devices = self.0.list_all_devices()?;
        let listed = match direction {
            DeviceDirection::Input => devices.input_devices,
            DeviceDirection::Output => devices.output_devices,
        };
        if listed.iter().any(|device| device.id == id) {
            Ok(())
        } else {
            Err(DeviceError::DeviceNotFound {
                direction,
                id: id.to_string(),
            })
        }
    }
}

impl AudioHost for TestAudioHost {
    type InputStream = ();
    type OutputStream = ();

    fn list_all_devices(&self) -> Result<AudioDeviceList, DeviceError> {
        self.0.list_all_devices()
    }

    fn input_sample_rate(&self, device_id: Option<&str>) -> Result<u32, DeviceError> {
        self.listed(DeviceDirection::Input, device_id)?;
        self.0.input_sample_rate(device_id)
    }

    fn open_input(
        &self,
        device_id: Option<&str>,
        error_callback: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioInput + Send + 'static, u32, Self::InputStream), DeviceError> {
        self.listed(DeviceDirection::Input, device_id)?;
        self.0.open_input(device_id, error_callback)
    }

    fn open_output(
        &self,
        device_id: Option<&str>,
        error_callback: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioOutput + Send + 'static, u32, Self::OutputStream), DeviceError> {
        self.listed(DeviceDirection::Output, device_id)?;
        self.0.open_output(device_id, error_callback)
    }
}

#[derive(Debug, Clone)]
pub(super) struct FrameCapture {
    indices: Arc<Mutex<VecDeque<usize>>>,
}

impl FrameCapture {
    fn record(&self, index: usize) {
        let mut indices = self.indices.lock().unwrap();
        if indices.len() == CAPTURE_CAPACITY {
            indices.pop_front();
        }
        indices.push_back(index);
    }

    pub(super) fn drain(&self) -> Vec<usize> {
        self.indices.lock().unwrap().drain(..).collect()
    }
}

impl Default for FrameCapture {
    fn default() -> Self {
        Self {
            indices: Arc::new(Mutex::new(VecDeque::with_capacity(CAPTURE_CAPACITY))),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct SequencedInput {
    counter: Arc<AtomicUsize>,
}

impl SequencedInput {
    fn new() -> Self {
        Self {
            counter: Arc::new(AtomicUsize::new(1)),
        }
    }
}

impl AudioInput for SequencedInput {
    fn read_into(&mut self, samples: &mut [f32]) -> Result<usize, Error> {
        let frame_seconds = samples.len() as f64 / SAMPLE_RATE as f64;
        if frame_seconds > 0.0 {
            thread::sleep(Duration::from_secs_f64(frame_seconds));
        }
        let index = self.counter.fetch_add(1, Ordering::Relaxed);
        samples.fill(index as f32 * FRAME_STEP);
        Ok(samples.len())
    }
}

#[derive(Debug, Clone)]
pub(super) struct CapturingOutput {
    capture: FrameCapture,
}

impl CapturingOutput {
    fn new(capture: FrameCapture) -> Self {
        Self { capture }
    }
}

impl AudioOutput for CapturingOutput {
    fn is_full(&self) -> bool {
        false
    }

    fn write_samples(&mut self, samples: &[f32]) -> Result<usize, Error> {
        let index = (samples[0] / FRAME_STEP).round() as usize;
        self.capture.record(index);
        Ok(0)
    }
}

pub(super) fn host() -> (TestAudioHost, FrameCapture) {
    let capture = FrameCapture::default();
    let host = TestAudioHost(MockAudioHost::new(
        SequencedInput::new(),
        SAMPLE_RATE,
        CapturingOutput::new(capture.clone()),
        SAMPLE_RATE,
    ));
    (host, capture)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use telepathy_audio::devices::AudioHost;

    #[test]
    fn input_numbers_each_frame_and_takes_the_time_the_frame_lasts() {
        let mut input = SequencedInput::new();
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

        assert_eq!(capture.drain(), vec![1, 2, 3, 4]);
    }

    #[test]
    fn capture_decodes_samples_and_drains_atomically() {
        let capture = FrameCapture::default();
        let mut output = CapturingOutput::new(capture.clone());
        output.write_samples(&[3.0 * FRAME_STEP]).unwrap();

        assert_eq!(capture.drain(), vec![3]);
        assert!(capture.drain().is_empty());
    }

    #[test]
    fn capture_discards_oldest_index_at_capacity() {
        let capture = FrameCapture::default();
        let mut output = CapturingOutput::new(capture.clone());
        for index in 1..=CAPTURE_CAPACITY + 1 {
            output.write_samples(&[index as f32 * FRAME_STEP]).unwrap();
        }

        let indices = capture.drain();
        assert_eq!(indices.len(), CAPTURE_CAPACITY);
        assert_eq!(indices.first(), Some(&2));
        assert_eq!(indices.last(), Some(&(CAPTURE_CAPACITY + 1)));
    }
}
