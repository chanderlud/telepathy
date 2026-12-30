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

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn resampler_factory_same_rate_returns_none() {
        let result = resampler_factory(48_000, 48_000, 1, 480, FixedSync::Input).unwrap();
        assert!(result.is_none());
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn resampler_factory_different_rates_returns_some() {
        let result = resampler_factory(48_000, 44_100, 1, 480, FixedSync::Input).unwrap();
        assert!(result.is_some());
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn resampler_factory_zero_channel_errors() {
        let result = resampler_factory(48_000, 44_100, 0, 480, FixedSync::Input);
        assert!(result.is_err());
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn resampler_factory_zero_size_errors() {
        let result = resampler_factory(48_000, 44_100, 1, 0, FixedSync::Input);
        assert!(result.is_err());
    }
}
