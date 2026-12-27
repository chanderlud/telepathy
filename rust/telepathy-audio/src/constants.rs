pub use nnnoiseless::FRAME_SIZE;

/// Consecutive silent frames that are still sent before silence is dropped. They
/// last 400 ms at 48 kHz, so that pauses inside speech are not cut.
pub const MINIMUM_SILENCE_LENGTH: u16 = 40;

/// Samples in the fade that hides the click when an output stream runs dry or
/// recovers, 1 ms at 48 kHz.
pub(crate) const TRANSITION_LENGTH: usize = 48;
