use telepathy_audio::Error;
use telepathy_audio::processor::AudioInput;

pub const TEST_SAMPLE_RATE: usize = 48_000;

/// Generates a 440 Hz sine wave at half amplitude for a fixed number of samples.
pub struct TestAudioInput {
    samples_remaining: usize,
    phase: f64,
}

impl TestAudioInput {
    pub fn new(total_samples: usize) -> Self {
        Self {
            samples_remaining: total_samples,
            phase: 0.0,
        }
    }
}

impl AudioInput for TestAudioInput {
    fn read_into(&mut self, dst: &mut [f32]) -> Result<usize, Error> {
        if self.samples_remaining == 0 {
            return Ok(0);
        }

        let to_read = dst.len().min(self.samples_remaining);
        for sample in dst.iter_mut().take(to_read) {
            *sample = (self.phase.sin() as f32) * 0.5;
            self.phase += 2.0 * std::f64::consts::PI * 440.0 / TEST_SAMPLE_RATE as f64;
        }
        self.samples_remaining -= to_read;
        Ok(to_read)
    }
}

#[derive(Clone)]
pub struct PatternAudioInput {
    samples: Vec<f32>,
    position: usize,
}

impl PatternAudioInput {
    pub fn new(samples: Vec<f32>) -> Self {
        Self {
            samples,
            position: 0,
        }
    }
}

impl AudioInput for PatternAudioInput {
    fn read_into(&mut self, dst: &mut [f32]) -> Result<usize, Error> {
        if self.position >= self.samples.len() {
            return Ok(0);
        }

        let to_read = dst.len().min(self.samples.len() - self.position);
        dst[..to_read].copy_from_slice(&self.samples[self.position..self.position + to_read]);
        self.position += to_read;
        Ok(to_read)
    }
}
