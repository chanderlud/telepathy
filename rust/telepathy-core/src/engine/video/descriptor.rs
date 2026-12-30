use super::{VideoCodec, VideoMediaFormat, VideoSource};
use speedy::{Readable, Writable};

pub(crate) const MAX_VIDEO_DIMENSION: u32 = 16_384;

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VideoMediaDescriptor {
    source: VideoSource,
    format: VideoMediaFormat,
    width: u32,
    height: u32,
}

impl VideoMediaDescriptor {
    #[cfg_attr(
        not(any(target_os = "windows", target_os = "macos", target_os = "linux")),
        expect(
            dead_code,
            reason = "only used by the desktop ffmpeg backend and tests"
        )
    )]
    pub(crate) const fn display(codec: VideoCodec, width: u32, height: u32) -> Self {
        Self {
            source: VideoSource::Display,
            format: VideoMediaFormat::MpegTs(codec),
            width,
            height,
        }
    }

    pub(crate) const fn source(self) -> VideoSource {
        self.source
    }

    pub(crate) const fn codec(self) -> VideoCodec {
        match self.format {
            VideoMediaFormat::MpegTs(codec) => codec,
        }
    }

    #[cfg(test)]
    pub(crate) const fn dimensions(self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub(crate) const fn is_valid(self) -> bool {
        // A display captured at native size can negotiate before the first frame reveals its dimensions.
        matches!(
            (self.width, self.height),
            (0, 0) | (1..=MAX_VIDEO_DIMENSION, 1..=MAX_VIDEO_DIMENSION)
        )
    }
}
