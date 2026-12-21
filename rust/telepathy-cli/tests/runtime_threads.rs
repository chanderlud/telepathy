//! The CLI runtime's thread budget: system tests run dozens of CLIs in one
//! container, so each one keeps a small fixed set of threads, and the smaller
//! pool must still make progress while a stall parks a call on a worker.

use base64::Engine;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

const BOUND: Duration = Duration::from_secs(10);
const STARTUP_BOUND: Duration = Duration::from_secs(30);

struct Cli {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<Value>,
}

impl Cli {
    fn spawn(extra_args: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_telepathy-cli"))
            .arg("--system-test-audio")
            .args(["--bind-address", "127.0.0.1"])
            .args(extra_args)
            .env_remove("TELEPATHY_CLI_WORKER_THREADS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn telepathy-cli");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let value = serde_json::from_str(&line)
                    .unwrap_or_else(|error| panic!("non-JSON output {line:?}: {error}"));
                if tx.send(value).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            stdin,
            lines,
        }
    }

    fn send(&mut self, command: Value) {
        writeln!(self.stdin, "{command}").expect("write command");
        self.stdin.flush().expect("flush command");
    }

    fn wait_for(&self, what: &str, bound: Duration, predicate: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + bound;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(remaining) {
                Ok(value) if predicate(&value) => return value,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => panic!("no {what} within {bound:?}"),
                Err(RecvTimeoutError::Disconnected) => {
                    panic!("CLI stdout closed while waiting for {what}")
                }
            }
        }
    }

    fn ack(&self, id: &str, bound: Duration) -> Value {
        self.wait_for(&format!("ack for {id}"), bound, |value| {
            value["kind"] == "ack" && value["id"] == id
        })
    }

    fn command_ok(&mut self, command: Value) {
        let id = command["id"].as_str().expect("command id").to_string();
        self.send(command);
        let ack = self.ack(&id, BOUND);
        assert_eq!(ack["ok"], true, "{id} failed: {ack}");
    }

    fn wait_ready(&self) {
        self.wait_for("ready event", BOUND, |value| value["type"] == "ready");
    }

    fn bring_to_active(&mut self) {
        self.wait_ready();
        let mut key = [0_u8; 32];
        key[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        key[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        let key_b64 = base64::engine::general_purpose::STANDARD.encode(key);
        self.command_ok(
            json!({"id": "identity", "cmd": "set_identity", "args": {"key_b64": key_b64}}),
        );
        self.command_ok(json!({"id": "start", "cmd": "start_manager"}));
        self.wait_for("manager Active", STARTUP_BOUND, |value| {
            value["type"] == "manager_active" && value.get("Active").is_some()
        });
    }

    #[cfg(target_os = "linux")]
    fn thread_count(&self) -> usize {
        std::fs::read_dir(format!("/proc/{}/task", self.child.id()))
            .expect("read the CLI's task list")
            .count()
    }

    fn shutdown(mut self) {
        self.command_ok(json!({"id": "shutdown", "cmd": "shutdown"}));
        let deadline = Instant::now() + BOUND;
        loop {
            if let Some(status) = self.child.try_wait().expect("poll telepathy-cli") {
                assert!(status.success(), "CLI exited with {status}");
                return;
            }
            assert!(
                Instant::now() < deadline,
                "CLI did not exit within {BOUND:?} of shutdown"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Cli {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// An idle CLI keeps main, the stdin reader and the default two workers.
/// Blocking-pool threads (stdout writes, DNS lookups while the manager starts)
/// come and go, and exit after tokio's 10 s idle keep-alive, so the count is
/// awaited rather than sampled once. Before the runtime was sized explicitly
/// the CLI kept one worker per core: 22 threads on a 20-core workspace.
#[cfg(target_os = "linux")]
#[test]
fn idle_cli_keeps_a_small_thread_budget() {
    const IDLE_BOUND: usize = 5;
    let mut cli = Cli::spawn(&[]);
    cli.bring_to_active();
    let mut wide = Cli::spawn(&["--worker-threads", "6"]);
    wide.bring_to_active();
    // main, the stdin reader and six workers never exit while the CLI runs.
    assert!(
        wide.thread_count() >= 8,
        "--worker-threads 6 runs only {} threads",
        wide.thread_count()
    );
    wide.shutdown();

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut threads = cli.thread_count();
    while threads > IDLE_BOUND && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
        threads = cli.thread_count();
    }
    assert!(
        threads <= IDLE_BOUND,
        "an idle CLI with an active manager still runs {threads} threads after 20 s; \
         expected at most {IDLE_BOUND}"
    );
    cli.shutdown();
}

/// A parked audio stall blocks the worker that called the audio host. With a
/// single worker, the stall must still hand the runtime on: the command loop
/// keeps answering, and releasing the stall lets the parked call finish.
#[test]
fn parked_audio_input_does_not_starve_a_one_worker_runtime() {
    let mut cli = Cli::spawn(&["--worker-threads", "1"]);
    cli.bring_to_active();
    cli.command_ok(
        json!({"id": "stall", "cmd": "stall_callback", "args": {"kind": "audio_input_open"}}),
    );
    cli.command_ok(json!({"id": "loopback", "cmd": "audio_test"}));
    cli.wait_for("the audio test parking in open_input", BOUND, |value| {
        value["type"] == "callback_stalled" && value["callback"] == "audio_input_open"
    });

    // list_devices runs on the sequential command loop, a runtime task.
    cli.send(json!({"id": "devices-while-parked", "cmd": "list_devices"}));
    let devices = cli.wait_for("list_devices while audio input is parked", BOUND, |value| {
        value["id"] == "devices-while-parked"
    });
    assert_eq!(devices["kind"], "result", "list_devices failed: {devices}");

    cli.command_ok(
        json!({"id": "release", "cmd": "release_callback", "args": {"kind": "audio_input_open"}}),
    );
    cli.wait_for(
        "statistics from the released audio test",
        STARTUP_BOUND,
        |value| value["type"] == "statistics",
    );
    cli.send(json!({"id": "end", "cmd": "end_call"}));
    let result = cli.wait_for("the audio test result", BOUND, |value| {
        value["type"] == "audio_test_result" && value["request_id"] == "loopback"
    });
    assert_eq!(result["ok"], true, "audio test failed: {result}");
    cli.shutdown();
}

#[test]
fn invalid_worker_threads_is_a_startup_failure() {
    let mut cli = Cli::spawn(&["--worker-threads", "0"]);
    let error = cli.wait_for("the startup error", BOUND, |value| value["type"] == "error");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|message| message.contains("--worker-threads: 0")),
        "unexpected startup error: {error}"
    );
    let status = cli.child.wait().expect("wait for telepathy-cli");
    assert!(!status.success());
}
