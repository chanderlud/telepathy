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

/// Appends to the current day's trace file until it reaches
/// [MAX_TRACE_FILE_LENGTH], then drops records until the next day. The appender
/// limits only how many files it keeps, and a peer decides how many records its
/// messages cause.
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

/// The daily trace file below [dir], or [`None`] when no file can be created
/// there. An iOS app's working directory is read-only, and so is the one an
/// app started from the dock has; logging then stays on the Dart stream
/// instead of failing the start-up.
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
mod tests {
    use super::{
        FrontendLogLevel, MAX_FRONTEND_MESSAGE_LENGTH, MAX_TRACE_FILE_LENGTH, MAX_TRACE_FILES,
        RELEASE_FILTER, TRACE_DIRECTORY, TRACE_FILE_PREFIX, log_frontend, rolling_file_appender,
        trace_file_layer,
    };
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use tracing_subscriber::EnvFilter;
    use tracing_subscriber::fmt::MakeWriter;
    use tracing_subscriber::prelude::__tracing_subscriber_SubscriberExt;

    /// Collects what a layer writes, standing in for the trace file.
    #[derive(Clone, Default)]
    struct CapturedTrace(Arc<Mutex<Vec<u8>>>);

    impl CapturedTrace {
        fn records(&self) -> Vec<serde_json::Value> {
            String::from_utf8(self.0.lock().unwrap().clone())
                .expect("utf-8 trace")
                .lines()
                .map(|line| serde_json::from_str(line).expect("one JSON record per line"))
                .collect()
        }
    }

    impl std::io::Write for CapturedTrace {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for CapturedTrace {
        type Writer = Self;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    /// A fresh directory, removed with whatever it holds when dropped.
    struct ScratchDir(PathBuf);

    impl ScratchDir {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("telepathy-trace-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("scratch directory");
            ScratchDir(dir)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }

        /// The names of the trace files, oldest first.
        fn trace_files(&self) -> Vec<String> {
            let mut names: Vec<_> = std::fs::read_dir(self.0.join(TRACE_DIRECTORY))
                .expect("trace directory")
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .filter(|name| name.starts_with(TRACE_FILE_PREFIX))
                .collect();
            names.sort();
            names
        }

        fn set_read_only(&self, read_only: bool) {
            let mut permissions = std::fs::metadata(&self.0)
                .expect("scratch directory")
                .permissions();
            permissions.set_readonly(read_only);
            std::fs::set_permissions(&self.0, permissions).expect("scratch permissions");
        }
    }

    impl Drop for ScratchDir {
        fn drop(&mut self) {
            self.set_read_only(false);
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn release_trace_keeps_frontend_warnings_and_errors() {
        let trace = CapturedTrace::default();
        let subscriber = tracing_subscriber::registry()
            .with(EnvFilter::new(RELEASE_FILTER))
            .with(trace_file_layer(trace.clone()));

        tracing::subscriber::with_default(subscriber, || {
            log_frontend(
                FrontendLogLevel::Warning,
                "invalid stored network config, using defaults: FormatException".to_string(),
            );
            log_frontend(
                FrontendLogLevel::Error,
                "RenderFlex overflowed by 42 pixels on the right.\n#0 RenderFlex.paint (\u{1F4FA})"
                    .to_string(),
            );
        });

        let records = trace.records();
        let summary: Vec<_> = records
            .iter()
            .map(|record| {
                (
                    record["level"].as_str().unwrap(),
                    record["target"].as_str().unwrap(),
                    record["event"].as_str().unwrap(),
                    record["message"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                (
                    "WARN",
                    "telepathy_core::frontend",
                    "frontend_warning",
                    "invalid stored network config, using defaults: FormatException",
                ),
                (
                    "ERROR",
                    "telepathy_core::frontend",
                    "frontend_error",
                    "RenderFlex overflowed by 42 pixels on the right.\n#0 RenderFlex.paint (\u{1F4FA})",
                ),
            ]
        );
    }

    #[test]
    fn an_oversized_frontend_message_is_cut_between_characters() {
        let trace = CapturedTrace::default();
        let subscriber = tracing_subscriber::registry().with(trace_file_layer(trace.clone()));
        let kept = "x".repeat(MAX_FRONTEND_MESSAGE_LENGTH - 1);

        tracing::subscriber::with_default(subscriber, || {
            log_frontend(
                FrontendLogLevel::Error,
                format!("{kept}\u{1F4FA} and the rest of the widget tree"),
            );
        });

        let records = trace.records();
        let message = records[0]["message"].as_str().unwrap();
        assert_eq!(message.len(), kept.len());
        assert!(message == kept);
    }

    #[test]
    fn a_writable_directory_gets_the_trace_file() {
        let dir = ScratchDir::new("writable");

        assert!(rolling_file_appender(dir.path()).is_some());
    }

    #[test]
    fn old_trace_files_are_deleted_and_other_files_are_kept() {
        let dir = ScratchDir::new("retention");
        let traces = dir.path().join(TRACE_DIRECTORY);
        std::fs::create_dir_all(&traces).unwrap();
        for day in 1..=9 {
            let name = format!("{TRACE_FILE_PREFIX}.2026-03-0{day}");
            std::fs::write(traces.join(name), "{}\n").unwrap();
        }
        let notes = traces.join("notes.txt");
        let export = dir.path().join(format!("{TRACE_FILE_PREFIX}.export"));
        std::fs::write(&notes, "Gerät wechseln").unwrap();
        std::fs::write(&export, "für den Support").unwrap();

        let appender = rolling_file_appender(dir.path());

        assert!(appender.is_some());
        let kept = dir.trace_files();
        assert_eq!(kept.len(), MAX_TRACE_FILES);
        assert!(
            !kept.last().unwrap().contains("2026-03"),
            "today's file is one of the kept files"
        );
        assert!(notes.exists());
        assert!(export.exists());
    }

    #[test]
    fn a_trace_file_stops_growing_at_its_limit_across_restarts() {
        let dir = ScratchDir::new("size");
        let line = b"{\"event\":\"session_opened\"}\n";
        drop(rolling_file_appender(dir.path()).expect("trace file"));
        let today = dir
            .path()
            .join(TRACE_DIRECTORY)
            .join(dir.trace_files().pop().expect("today's file"));
        std::fs::File::options()
            .write(true)
            .open(&today)
            .unwrap()
            .set_len(MAX_TRACE_FILE_LENGTH - line.len() as u64)
            .unwrap();

        let mut appender = rolling_file_appender(dir.path()).expect("trace file");
        appender.write_all(line).unwrap();
        assert_eq!(
            std::fs::metadata(&today).unwrap().len(),
            MAX_TRACE_FILE_LENGTH,
            "a record that fits is written"
        );
        appender.write_all(line).unwrap();
        assert_eq!(
            std::fs::metadata(&today).unwrap().len(),
            MAX_TRACE_FILE_LENGTH,
            "a record past the limit is dropped"
        );
    }

    #[test]
    fn a_read_only_directory_gets_no_trace_file() {
        let dir = ScratchDir::new("read-only");
        dir.set_read_only(true);
        // A privileged process can write regardless of the permissions, and
        // then this test cannot create the condition.
        if std::fs::File::create(dir.path().join("probe")).is_ok() {
            return;
        }

        assert!(
            rolling_file_appender(dir.path()).is_none(),
            "the working directory of an iOS app is read-only"
        );
    }
}
