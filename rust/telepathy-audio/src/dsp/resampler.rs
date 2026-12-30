use crate::error::{Error, ProcessingError};
use rubato::{Fft, FixedSync, WindowFunction};

/// Returns `None` when the rates are equal, so that callers pass samples through.
/// `size` is the number of frames per channel on the side that `mode` fixes.
pub fn resampler_factory(
    input_rate: usize,
    output_rate: usize,
    channels: usize,
    size: usize,
    mode: FixedSync,
) -> Result<Option<Fft<f32>>, Error> {
    if input_rate == output_rate {
        Ok(None)
    } else if channels == 0 {
        Err(Error::Processing(ProcessingError::ResamplerZeroChannels))
    } else {
        Ok(Some(Fft::<f32>::new_custom(
            input_rate,
            output_rate,
            size,
            1,
            channels,
            WindowFunction::BlackmanHarris2,
            mode,
        )?))
    }
}
