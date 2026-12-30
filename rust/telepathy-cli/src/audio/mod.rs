//! Audio hosts that let system tests stall a device or follow each frame.

mod capture;
mod stalling;

pub use capture::{FrameCapture, host as capturing_host};
pub use stalling::StallingAudioHost;
