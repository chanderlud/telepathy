mod input_frames;
mod input_level;
mod input_muting;
mod output_failures;
mod output_frames;
mod ring_buffer;

use atomic_float::AtomicF32;
use nnnoiseless::DenoiseState;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;
use telepathy_audio::io::AudioDataSink;
use telepathy_audio::processor::{
    AudioInput, InputEffects, InputProcessorState, OutputProcessorState, process_input,
};

/// How long a processor may take to finish input that is already available.
const PROCESSOR_DEADLINE: Duration = Duration::from_secs(20);

pub fn make_input_state(
    input_volume: &Arc<AtomicF32>,
    rms_threshold: &Arc<AtomicF32>,
    muted: &Arc<AtomicBool>,
    rms_sender: Arc<AtomicF32>,
) -> InputProcessorState {
    InputProcessorState::new(input_volume, rms_threshold, muted, rms_sender)
}

pub fn make_output_state(
    output_volume: &Arc<AtomicF32>,
    rms_sender: Arc<AtomicF32>,
    deafened: &Arc<AtomicBool>,
    loss_sender: Arc<AtomicUsize>,
) -> OutputProcessorState {
    OutputProcessorState::new(output_volume, rms_sender, deafened, loss_sender)
}

/// Runs an input processor on its own thread and fails the test when it has not
/// returned by the deadline, which is what a processor that spins looks like.
fn run_input_processor(
    input: impl AudioInput + Send + 'static,
    sink: impl AudioDataSink,
    input_rate: usize,
    output_rate: usize,
    denoiser: Option<Box<DenoiseState<'static>>>,
    state: InputProcessorState,
) {
    let (finished, result) = mpsc::channel();
    thread::spawn(move || {
        let _ = finished.send(process_input(
            input,
            &sink,
            input_rate,
            output_rate,
            state,
            InputEffects::fixed(denoiser, None),
        ));
    });
    result
        .recv_timeout(PROCESSOR_DEADLINE)
        .expect("the input processor returns instead of spinning or panicking")
        .expect("the input processor ends without an error");
}

fn flatten_recorded(recorded: &Arc<std::sync::Mutex<Vec<Vec<f32>>>>) -> Vec<f32> {
    recorded.lock().unwrap().iter().flatten().copied().collect()
}

fn assert_i16_content_close(actual: &[f32], expected: &[i16], tolerance: i16) {
    assert_eq!(actual.len(), expected.len());
    let scale = 1.0_f32 / i16::MAX as f32;
    for (idx, (actual, expected)) in actual.iter().zip(expected.iter()).enumerate() {
        let expected = *expected as f32 * scale;
        let diff = (actual - expected).abs();
        let allowed = tolerance as f32 * scale;
        assert!(
            diff <= allowed,
            "sample {idx} mismatch: expected {expected}, got {actual}, diff {diff}"
        );
    }
}
