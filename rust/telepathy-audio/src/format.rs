//! The channel count and sample rate of an audio file.

use crate::error::AudioFileError;
use std::ops::RangeInclusive;

const MAX_CHANNELS: u16 = 8;
const SAMPLE_RATES: RangeInclusive<u32> = 8_000..=192_000;

/// A channel count and sample rate that playback supports.
///
/// Playback buffers grow with the channel count and with the ratio between the
/// device rate and the file rate, and a contact chooses both when it sends a
/// ringtone. Checking the two together here bounds every buffer sized from
/// them. Local device rates are not limited by this type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AudioFormat {
    channels: u16,
    sample_rate: u32,
}

impl AudioFormat {
    pub(crate) fn new(channels: u16, sample_rate: u32) -> Result<Self, AudioFileError> {
        if channels == 0 {
            return Err(AudioFileError::ZeroChannels);
        }
        if sample_rate == 0 {
            return Err(AudioFileError::ZeroSampleRate);
        }
        if channels > MAX_CHANNELS || !SAMPLE_RATES.contains(&sample_rate) {
            return Err(AudioFileError::UnsupportedFormat {
                channels,
                sample_rate,
            });
        }
        Ok(Self {
            channels,
            sample_rate,
        })
    }

    pub(crate) fn channels(self) -> usize {
        self.channels as usize
    }

    pub(crate) fn sample_rate(self) -> u32 {
        self.sample_rate
    }
}
