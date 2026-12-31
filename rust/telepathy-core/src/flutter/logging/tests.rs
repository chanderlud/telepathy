use super::{
    FrontendLogLevel, MAX_TRACE_FILES, RELEASE_FILTER, TRACE_DIRECTORY, TRACE_FILE_PREFIX,
    log_frontend, rolling_file_appender, trace_file_layer,
};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::prelude::__tracing_subscriber_SubscriberExt;

/// 64 MiB.
const LARGEST_TRACE_FILE: u64 = 67_108_864;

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
    let kept = "x".repeat(16_383);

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
        .set_len(LARGEST_TRACE_FILE - line.len() as u64)
        .unwrap();

    let mut appender = rolling_file_appender(dir.path()).expect("trace file");
    appender.write_all(line).unwrap();
    assert_eq!(
        std::fs::metadata(&today).unwrap().len(),
        LARGEST_TRACE_FILE,
        "a record that fits is written"
    );
    appender.write_all(line).unwrap();
    assert_eq!(
        std::fs::metadata(&today).unwrap().len(),
        LARGEST_TRACE_FILE,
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
