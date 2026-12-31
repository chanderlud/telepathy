/// Failures raised by invalid builder configuration.
#[derive(Debug)]
#[non_exhaustive]
pub enum ConfigError {
    /// An input builder has no data sink set via `callback()` or `sink()`.
    MissingDataSink,
    /// An output builder has no data source set via `source()`.
    MissingDataSource,
    /// A WASM input builder has no `WebAudioWrapper` set.
    MissingWebAudioWrapper,
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::MissingDataSink => {
                write!(
                    f,
                    "a data sink must be set via callback() or sink() before build()"
                )
            }
            ConfigError::MissingDataSource => {
                write!(f, "a data source must be set via source() before build()")
            }
            ConfigError::MissingWebAudioWrapper => write!(
                f,
                "WebAudioWrapper must be set via web_audio_wrapper() before calling build() on WASM targets"
            ),
        }
    }
}

impl std::error::Error for ConfigError {}
