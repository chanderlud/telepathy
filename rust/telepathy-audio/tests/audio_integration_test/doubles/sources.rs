use bytes::Bytes;
use std::collections::VecDeque;
use std::sync::Mutex;
use telepathy_audio::FRAME_SIZE;
use telepathy_audio::io::traits::{AudioDataSource, ClosedOrFailed};

pub struct SineSource {
    state: Mutex<SineSourceState>,
}

impl SineSource {
    pub fn new(frames: usize, sample_rate: usize, frequency_hz: f64, amplitude: f32) -> Self {
        Self {
            state: Mutex::new(SineSourceState {
                frames_remaining: frames,
                phase: 0.0,
                phase_step: 2.0 * std::f64::consts::PI * frequency_hz / sample_rate as f64,
                amplitude,
            }),
        }
    }
}

impl AudioDataSource for SineSource {
    fn recv(&self) -> Result<Bytes, ClosedOrFailed> {
        let mut state = self.state.lock().unwrap();
        if state.frames_remaining == 0 {
            return Err(ClosedOrFailed::Closed);
        }

        let mut frame = Vec::with_capacity(FRAME_SIZE * 2);
        for _ in 0..FRAME_SIZE {
            let sample = (state.phase.sin() as f32 * state.amplitude * i16::MAX as f32)
                .round()
                .clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            frame.extend_from_slice(&sample.to_ne_bytes());
            state.phase += state.phase_step;
        }
        state.frames_remaining -= 1;
        Ok(Bytes::from(frame))
    }
}

struct SineSourceState {
    frames_remaining: usize,
    phase: f64,
    phase_step: f64,
    amplitude: f32,
}

/// `AudioDataSource` backed by a pre-populated queue of encoded frames.
pub struct QueueSource {
    inner: Mutex<VecDeque<Bytes>>,
}

impl QueueSource {
    pub fn new(frames: Vec<Bytes>) -> Self {
        Self {
            inner: Mutex::new(frames.into()),
        }
    }
}

impl AudioDataSource for QueueSource {
    fn recv(&self) -> Result<Bytes, ClosedOrFailed> {
        let mut guard = self.inner.lock().unwrap();
        guard.pop_front().ok_or(ClosedOrFailed::Closed)
    }
}

pub struct FailingSource;

impl AudioDataSource for FailingSource {
    fn recv(&self) -> Result<Bytes, ClosedOrFailed> {
        Err(ClosedOrFailed::Failed(std::io::Error::other(
            "intentional source failure",
        )))
    }
}
