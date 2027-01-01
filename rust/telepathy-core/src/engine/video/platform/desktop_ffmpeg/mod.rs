//! Captures and plays shares with the FFmpeg that is installed on the computer.

mod capture;
mod playback;
mod probe;
mod process;

pub(crate) use capture::{prepare_sender, run_sender};
pub(crate) use playback::run_receiver;
pub(crate) use probe::{encoder_from_str, probe_capabilities};

#[cfg(test)]
mod tests;
