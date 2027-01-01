//! Stand-ins for microphones, speakers, sources and cpal devices, and the frames they carry.

mod frames;
mod microphones;
mod scripted_device;
mod sources;
mod speakers;

pub use frames::{
    bytes_to_i16_samples, patterned_samples, raw_frame_from_i16, raw_frame_with_start,
};
pub use microphones::{PatternAudioInput, TEST_SAMPLE_RATE, TestAudioInput};
pub(crate) use scripted_device::{Failure, ScriptedDevice};
pub use sources::{FailingSource, QueueSource, SineSource};
pub use speakers::{
    FailingAudioOutput, FullAudioOutput, PartialWriteOutput, PartiallyFullOutput,
    RecordingAudioOutput, RecordingFullOutput, TestAudioOutput,
};
