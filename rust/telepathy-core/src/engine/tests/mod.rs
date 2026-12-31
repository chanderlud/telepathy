//! What the unit tests of several parts of the engine share.

mod endpoints;

pub(super) use endpoints::iroh_pair;

use crate::engine::video::{VideoCodec, VideoMediaDescriptor};

/// The descriptor of a shared display.
pub(super) fn display(width: u32, height: u32) -> VideoMediaDescriptor {
    VideoMediaDescriptor::display(VideoCodec::H264, width, height)
}
