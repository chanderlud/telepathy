use super::sea::decode_sea;
use super::wav::{AudioHeader, WavFrameSource};
use crate::error::{AudioFileError, Error};
use crate::format::AudioFormat;

/// The interleaved samples of a file.
pub(super) trait AudioFrameSource {
    /// Fills `output` and returns the number of frames per channel, or `None` at
    /// the end.
    fn next_frame(&mut self, output: &mut [f32]) -> Result<Option<usize>, Error>;

    /// Total number of sample frames per channel in the source.
    fn total_frame_count(&self) -> usize;

    fn format(&self) -> AudioFormat;
}

impl<T: AudioFrameSource + ?Sized> AudioFrameSource for Box<T> {
    fn next_frame(&mut self, output: &mut [f32]) -> Result<Option<usize>, Error> {
        (**self).next_frame(output)
    }

    fn total_frame_count(&self) -> usize {
        (**self).total_frame_count()
    }

    fn format(&self) -> AudioFormat {
        (**self).format()
    }
}

/// Decodes a SEA file in full, so call this from a blocking context.
pub(super) fn open_frame_source(bytes: Vec<u8>) -> Result<Box<dyn AudioFrameSource + Send>, Error> {
    let source: Box<dyn AudioFrameSource + Send> = if bytes.starts_with(b"RIFF") {
        let header = AudioHeader::try_from(&bytes[..])?;
        Box::new(WavFrameSource::new(bytes, header))
    } else {
        Box::new(decode_sea(&bytes)?)
    };

    if source.total_frame_count() == 0 {
        return Err(Error::AudioFile(AudioFileError::NoAudio));
    }
    Ok(source)
}
