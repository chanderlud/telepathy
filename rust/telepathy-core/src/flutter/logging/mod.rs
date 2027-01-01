use crate::frb_generated::StreamSink;
use flutter_rust_bridge::frb;
use std::io;
use std::io::Write;
// Android logs to the Dart stream alone, so it has no trace file helper.
#[cfg(not(any(target_family = "wasm", target_os = "android")))]
use std::path::{Path, PathBuf};
use std::sync::{Once, OnceLock};
use tracing::{error, info, warn};
#[cfg(not(any(target_family = "wasm", target_os = "android")))]
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::prelude::__tracing_subscriber_SubscriberExt;

static INIT_LOGGER_ONCE: Once = Once::new();
#[cfg(not(any(target_family = "wasm", target_os = "android")))]
static TRACING_GUARD: OnceLock<tracing_appender::non_blocking::WorkerGuard> = OnceLock::new();
static SEND_TO_DART_LOG_STREAM: OnceLock<StreamSink<String>> = OnceLock::new();

/// Log levels when `RUST_LOG` is unset.
const DEBUG_FILTER: &str = "telepathy_core=debug,telepathy_audio=info,tracing_panic=error";
const RELEASE_FILTER: &str = "telepathy_core=warn,telepathy_audio=warn,tracing_panic=error";

/// Target of the records the frontend sends with [log_frontend]. It sits under
/// `telepathy_core` so the default filters keep them.
const FRONTEND_TARGET: &str = "telepathy_core::frontend";

/// The most bytes one frontend record keeps of its message.
const MAX_FRONTEND_MESSAGE_LENGTH: usize = 16 * 1024;

/// Trace files have a directory of their own because the appender deletes old
/// files by name prefix.
#[cfg(not(any(target_family = "wasm", target_os = "android")))]
const TRACE_DIRECTORY: &str = "telepathy-traces";
#[cfg(not(any(target_family = "wasm", target_os = "android")))]
const TRACE_FILE_PREFIX: &str = "telepathy-trace.log";
#[cfg(not(any(target_family = "wasm", target_os = "android")))]
const MAX_TRACE_FILES: usize = 7;
#[cfg(not(any(target_family = "wasm", target_os = "android")))]
const MAX_TRACE_FILE_LENGTH: u64 = 64 * 1024 * 1024;

/// Severity of a record the frontend writes to the trace.
pub enum FrontendLogLevel {
    Warning,
    Error,
}

/// Appends to the day's trace file until it reaches [MAX_TRACE_FILE_LENGTH], then drops
/// records until the next day. A peer decides how many records its messages cause, and
/// the appender limits only the number of files.
#[cfg(not(any(target_family = "wasm", target_os = "android")))]
struct DailyTraceFile {
    appender: RollingFileAppender,
    directory: PathBuf,
}

#[cfg(not(any(target_family = "wasm", target_os = "android")))]
impl Write for DailyTraceFile {
    fn write(&mut self, record: &[u8]) -> io::Result<usize> {
        // The appender names its files by UTC date. Asking the file for its
        // length also counts what an earlier run or a second instance wrote.
        let today = chrono::Utc::now().format("%Y-%m-%d");
        let path = self.directory.join(format!("{TRACE_FILE_PREFIX}.{today}"));
        let length = std::fs::metadata(path).map_or(0, |file| file.len());
        if length + record.len() as u64 > MAX_TRACE_FILE_LENGTH {
            return Ok(record.len());
        }
        self.appender.write(record)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.appender.flush()
    }
}

#[derive(Clone, Copy)]
struct DartWriter;

impl<'a> MakeWriter<'a> for DartWriter {
    type Writer = DartLogWrite;

    fn make_writer(&'a self) -> Self::Writer {
        DartLogWrite { buffer: Vec::new() }
    }
}

struct DartLogWrite {
    buffer: Vec<u8>,
}

impl DartLogWrite {
    fn flush_lines(&mut self, force_tail: bool) {
        while let Some(idx) = self.buffer.iter().position(|b| *b == b'\n') {
            let line = self.buffer.drain(..=idx).collect::<Vec<u8>>();
            let text = String::from_utf8_lossy(&line);
            self.send_line(text.trim_end_matches('\n'));
        }

        if force_tail && !self.buffer.is_empty() {
            let tail = std::mem::take(&mut self.buffer);
            let text = String::from_utf8_lossy(&tail);
            self.send_line(text.trim_end_matches('\n'));
        }
    }

    fn send_line(&self, line: &str) {
        if line.is_empty() {
            return;
        }
        if let Some(stream) = SEND_TO_DART_LOG_STREAM.get() {
            _ = stream.add(line.to_string());
        }
    }
}

impl Write for DartLogWrite {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.buffer.extend_from_slice(buf);
        self.flush_lines(false);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_lines(true);
        Ok(())
    }
}

/// Records a frontend warning or error, such as a Flutter framework error, in
/// the trace so release builds keep it beside the backend's events.
#[frb(sync)]
pub fn log_frontend(level: FrontendLogLevel, mut message: String) {
    message.truncate(message.floor_char_boundary(MAX_FRONTEND_MESSAGE_LENGTH));
    match level {
        FrontendLogLevel::Warning => {
            warn!(target: FRONTEND_TARGET, event = "frontend_warning", "{message}");
        }
        FrontendLogLevel::Error => {
            error!(target: FRONTEND_TARGET, event = "frontend_error", "{message}");
        }
    }
}

/// The daily trace file below `dir`, or [`None`] when it cannot be created. An iOS app
/// and an app started from the dock have a read-only working directory.
#[cfg(not(any(target_family = "wasm", target_os = "android")))]
fn rolling_file_appender(dir: impl AsRef<Path>) -> Option<DailyTraceFile> {
    let directory = dir.as_ref().join(TRACE_DIRECTORY);
    // The appender looks for old files before it creates the directory. It
    // reports the error below if this fails.
    _ = std::fs::create_dir_all(&directory);
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(TRACE_FILE_PREFIX)
        .max_log_files(MAX_TRACE_FILES)
        .build(&directory)
        .map_err(|error| {
            // No subscriber exists yet for `warn!` to reach.
            eprintln!("trace file unavailable: {error}");
        })
        .ok()?;
    Some(DailyTraceFile {
        appender,
        directory,
    })
}

/// One JSON object per line, with the event's fields at the top level.
#[cfg(not(any(target_family = "wasm", target_os = "android")))]
fn trace_file_layer<S, W>(writer: W) -> impl tracing_subscriber::Layer<S>
where
    S: tracing::Subscriber + for<'span> tracing_subscriber::registry::LookupSpan<'span>,
    W: for<'writer> MakeWriter<'writer> + Send + Sync + 'static,
{
    tracing_subscriber::fmt::layer()
        .json()
        .flatten_event(true)
        .with_current_span(true)
        .with_span_list(true)
        .with_writer(writer)
}

#[frb(sync)]
pub fn create_log_stream(s: StreamSink<String>) {
    SEND_TO_DART_LOG_STREAM.get_or_init(|| s);
}

#[frb(sync)]
pub fn rust_set_up() {
    // https://stackoverflow.com/questions/30177845/how-to-initialize-the-logger-for-integration-tests
    INIT_LOGGER_ONCE.call_once(|| {
        let default_level = if cfg!(debug_assertions) {
            DEBUG_FILTER
        } else {
            RELEASE_FILTER
        };
        cfg_if::cfg_if! {
            if #[cfg(target_family = "wasm")] {
                let env_filter = EnvFilter::new(default_level);
                let wasm_layer = tracing_wasm::WASMLayer::default();
                // TODO dart_layer is not working correctly on WASM
                let subscriber = tracing_subscriber::registry()
                    .with(env_filter)
                    .with(wasm_layer);
                if let Err(error) = tracing::subscriber::set_global_default(subscriber) {
                    warn!(
                        "tracing subscriber already set, keeping existing subscriber (expected in hot reload / integration tests): {}",
                        error
                    );
                }
            } else {
                use tracing_subscriber::Layer;

                // The frontend already shows its own records in its console.
                let dart_layer = tracing_subscriber::fmt::layer()
                    .compact()
                    .with_ansi(false)
                    .with_writer(DartWriter)
                    .with_filter(tracing_subscriber::filter::filter_fn(|metadata| {
                        metadata.target() != FRONTEND_TARGET
                    }));

                let env_filter =
                    EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level));

                // Android's working directory is read-only; file logging is
                // desktop-only, and Android logs go to the Dart stream.
                #[cfg(not(target_os = "android"))]
                let subscriber = match rolling_file_appender(".") {
                    Some(rolling) => {
                        let (non_blocking_writer, guard) =
                            tracing_appender::non_blocking(rolling);
                        let _ = TRACING_GUARD.set(guard);
                        Box::new(
                            tracing_subscriber::registry()
                                .with(env_filter)
                                .with(dart_layer)
                                .with(trace_file_layer(non_blocking_writer)),
                        ) as Box<dyn tracing::Subscriber + Send + Sync>
                    }
                    None => Box::new(
                        tracing_subscriber::registry()
                            .with(env_filter)
                            .with(dart_layer),
                    ) as Box<dyn tracing::Subscriber + Send + Sync>,
                };
                #[cfg(target_os = "android")]
                let subscriber = tracing_subscriber::registry()
                    .with(env_filter)
                    .with(dart_layer);

                if let Err(error) = tracing::subscriber::set_global_default(subscriber) {
                    warn!(
                        "tracing subscriber already set, keeping existing subscriber (expected in hot reload / integration tests): {}",
                        error
                    );
                }
                std::panic::set_hook(Box::new(tracing_panic::panic_hook));
            }
        }

        info!(event = "logger_initialized");
    });
}

#[cfg(test)]
#[cfg(not(target_family = "wasm"))]
mod tests;
