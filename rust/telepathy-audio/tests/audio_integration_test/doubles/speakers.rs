use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use telepathy_audio::processor::AudioOutput;
use telepathy_audio::{ChannelError, Error};

/// Counting output that records the number of samples and frames written.
pub struct TestAudioOutput {
    samples_received: Arc<AtomicUsize>,
    frames_received: Arc<AtomicUsize>,
}

impl TestAudioOutput {
    pub fn new() -> (Self, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        let samples = Arc::new(AtomicUsize::new(0));
        let frames = Arc::new(AtomicUsize::new(0));
        (
            Self {
                samples_received: samples.clone(),
                frames_received: frames.clone(),
            },
            samples,
            frames,
        )
    }
}

impl AudioOutput for TestAudioOutput {
    fn is_full(&self) -> bool {
        false
    }

    fn write_samples(&mut self, samples: &[f32]) -> Result<usize, Error> {
        self.samples_received
            .fetch_add(samples.len(), Ordering::Relaxed);
        self.frames_received.fetch_add(1, Ordering::Relaxed);
        Ok(0)
    }
}

#[derive(Clone)]
pub struct RecordingAudioOutput {
    samples: Arc<Mutex<Vec<Vec<f32>>>>,
}

impl RecordingAudioOutput {
    pub fn new() -> (Self, Arc<Mutex<Vec<Vec<f32>>>>) {
        let samples = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                samples: samples.clone(),
            },
            samples,
        )
    }
}

impl AudioOutput for RecordingAudioOutput {
    fn is_full(&self) -> bool {
        false
    }

    fn write_samples(&mut self, samples: &[f32]) -> Result<usize, Error> {
        self.samples.lock().unwrap().push(samples.to_vec());
        Ok(0)
    }
}

pub struct FailingAudioOutput;

impl AudioOutput for FailingAudioOutput {
    fn is_full(&self) -> bool {
        false
    }

    fn write_samples(&mut self, _samples: &[f32]) -> Result<usize, Error> {
        Err(Error::Channel(ChannelError::DataSinkFailed(
            std::io::Error::other("intentional output failure"),
        )))
    }
}

/// Output that always reports itself as full, used to drive loss-tracking tests.
pub struct FullAudioOutput;

impl AudioOutput for FullAudioOutput {
    fn is_full(&self) -> bool {
        true
    }

    fn write_samples(&mut self, _samples: &[f32]) -> Result<usize, Error> {
        Ok(0)
    }
}

/// Output that always reports full and records any `write_samples` calls.
#[derive(Clone)]
pub struct RecordingFullOutput {
    recorded: Arc<Mutex<Vec<Vec<f32>>>>,
}

impl RecordingFullOutput {
    pub fn new() -> (Self, Arc<Mutex<Vec<Vec<f32>>>>) {
        let recorded = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                recorded: recorded.clone(),
            },
            recorded,
        )
    }
}

impl AudioOutput for RecordingFullOutput {
    fn is_full(&self) -> bool {
        true
    }

    fn write_samples(&mut self, samples: &[f32]) -> Result<usize, Error> {
        self.recorded.lock().unwrap().push(samples.to_vec());
        Ok(0)
    }
}

/// Output whose `is_full` follows a schedule and returns false after it.
#[derive(Clone)]
pub struct PartiallyFullOutput {
    schedule: Arc<Mutex<VecDeque<bool>>>,
    dropped_frames: Arc<AtomicUsize>,
    written_frames: Arc<AtomicUsize>,
    recorded: Arc<Mutex<Vec<Vec<f32>>>>,
}

impl PartiallyFullOutput {
    pub fn new(
        fullness_schedule: impl Into<VecDeque<bool>>,
    ) -> (
        Self,
        Arc<AtomicUsize>,
        Arc<AtomicUsize>,
        Arc<Mutex<Vec<Vec<f32>>>>,
    ) {
        let dropped_frames = Arc::new(AtomicUsize::new(0));
        let written_frames = Arc::new(AtomicUsize::new(0));
        let recorded = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                schedule: Arc::new(Mutex::new(fullness_schedule.into())),
                dropped_frames: dropped_frames.clone(),
                written_frames: written_frames.clone(),
                recorded: recorded.clone(),
            },
            dropped_frames,
            written_frames,
            recorded,
        )
    }
}

impl AudioOutput for PartiallyFullOutput {
    fn is_full(&self) -> bool {
        let full = self.schedule.lock().unwrap().pop_front().unwrap_or(false);
        if full {
            self.dropped_frames.fetch_add(1, Ordering::Relaxed);
        }
        full
    }

    fn write_samples(&mut self, samples: &[f32]) -> Result<usize, Error> {
        self.written_frames.fetch_add(1, Ordering::Relaxed);
        self.recorded.lock().unwrap().push(samples.to_vec());
        Ok(0)
    }
}

pub struct PartialWriteOutput {
    loss_per_write: usize,
    writes: Arc<AtomicUsize>,
    recorded: Arc<Mutex<Vec<Vec<f32>>>>,
}

impl PartialWriteOutput {
    pub fn new(loss_per_write: usize) -> (Self, Arc<AtomicUsize>, Arc<Mutex<Vec<Vec<f32>>>>) {
        let writes = Arc::new(AtomicUsize::new(0));
        let recorded = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                loss_per_write,
                writes: writes.clone(),
                recorded: recorded.clone(),
            },
            writes,
            recorded,
        )
    }
}

impl AudioOutput for PartialWriteOutput {
    fn is_full(&self) -> bool {
        false
    }

    fn write_samples(&mut self, samples: &[f32]) -> Result<usize, Error> {
        self.writes.fetch_add(1, Ordering::Relaxed);
        self.recorded.lock().unwrap().push(samples.to_vec());
        Ok(self.loss_per_write)
    }
}
