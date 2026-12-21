//! 2026-12-18 network race audit, CLI scope: process-level recreations.
//!
//! See docs/findings/2026-12-18-network-race-audit/cli-system.md for the
//! findings these tests recreate. Every test here FAILS on the current code.

use base64::Engine;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

/// How long a correct CLI needs to acknowledge and exit after `shutdown`.
const EXIT_BOUND: Duration = Duration::from_secs(10);
const STARTUP_BOUND: Duration = Duration::from_secs(30);

/// A `telepathy-cli` process with the mock audio host and a reader thread for
/// its NDJSON stdout, so every wait below is bounded and the process is always
/// reaped.
struct Cli {
    child: Child,
    stdin: Box<dyn Write + Send>,
    lines: Receiver<String>,
}

impl Cli {
    fn spawn() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_telepathy-cli"))
            .arg("--system-test-audio")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn telepathy-cli");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            while let Ok(read) = reader.read_line(&mut line) {
                if read == 0 {
                    break;
                }
                if tx.send(line.trim_end().to_string()).is_err() {
                    break;
                }
                line.clear();
            }
        });
        Self {
            child,
            stdin: Box::new(stdin),
            lines: rx,
        }
    }

    fn send(&mut self, command: Value) {
        writeln!(self.stdin, "{command}").expect("write command");
        self.stdin.flush().expect("flush command");
    }

    fn parse(line: &str) -> Value {
        serde_json::from_str(line)
            .unwrap_or_else(|error| panic!("CLI printed non-JSON output {line:?}: {error}"))
    }

    /// Reads output until `predicate` holds. If `abort_ack` is acknowledged
    /// with an error first, the setup the test relies on did not happen: that
    /// is a harness failure, never evidence for a finding.
    fn wait_for(
        &self,
        what: &str,
        bound: Duration,
        predicate: impl Fn(&Value) -> bool,
        abort_ack: Option<&str>,
    ) -> Value {
        let deadline = Instant::now() + bound;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                panic!("harness: no output for {what} within {bound:?}");
            }
            match self
                .lines
                .recv_timeout(remaining.min(Duration::from_millis(200)))
            {
                Ok(line) => {
                    let value = Self::parse(&line);
                    if let Some(id) = abort_ack
                        && value["kind"] == "ack"
                        && value["id"] == id
                        && value["ok"] == Value::Bool(false)
                    {
                        panic!("harness: command {id} failed before {what} was observed: {value}");
                    }
                    if predicate(&value) {
                        return value;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    panic!("harness: CLI stdout closed while waiting for {what}")
                }
            }
        }
    }

    fn wait_for_ack(&self, id: &str, bound: Duration) -> Value {
        self.wait_for(
            &format!("the ack for {id}"),
            bound,
            |value| value["kind"] == "ack" && value["id"] == id,
            None,
        )
    }

    /// Reads output for `bound`, waiting for the ack of `id`.
    fn ack_within(&self, id: &str, bound: Duration) -> Option<Value> {
        let deadline = Instant::now() + bound;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            match self.lines.recv_timeout(remaining) {
                Ok(line) => {
                    let value = Self::parse(&line);
                    if value["kind"] == "ack" && value["id"] == id {
                        return Some(value);
                    }
                }
                Err(RecvTimeoutError::Timeout) => return None,
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    /// Waits up to `bound` for the process to exit and returns its status
    /// with every output line seen meanwhile.
    fn collect_until_exit(&mut self, bound: Duration) -> (Option<ExitStatus>, Vec<Value>) {
        let deadline = Instant::now() + bound;
        let mut seen = Vec::new();
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    // The reader thread may still hold the last lines: read
                    // through its EOF, which disconnects the channel.
                    while let Ok(line) = self.lines.recv_timeout(EXIT_BOUND) {
                        if let Ok(value) = serde_json::from_str(&line) {
                            seen.push(value);
                        }
                    }
                    return (Some(status), seen);
                }
                Ok(None) => {}
                Err(error) => panic!("poll telepathy-cli: {error}"),
            }
            // A reader thread keeps draining stdout while the process lives.
            if Instant::now() >= deadline {
                while let Ok(line) = self.lines.try_recv() {
                    if let Ok(value) = serde_json::from_str(&line) {
                        seen.push(value);
                    }
                }
                return (None, seen);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Brings a fresh CLI to a ready runtime: `Active` after `start_manager`.
    fn bring_to_active(&mut self) {
        self.wait_for(
            "the ready event",
            EXIT_BOUND,
            |value| value["type"] == "ready",
            None,
        );
        self.set_identity();
        self.send(json!({"id": "start-1", "cmd": "start_manager"}));
        self.wait_for_ack("start-1", EXIT_BOUND);
        self.wait_for(
            "the manager reaching Active",
            STARTUP_BOUND,
            |value| value["type"] == "manager_active" && value.get("Active").is_some(),
            None,
        );
    }

    fn set_identity(&mut self) {
        let mut key = [0_u8; 32];
        key[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        key[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        let key_b64 = base64::engine::general_purpose::STANDARD.encode(key);
        self.send(json!({"id": "identity-1", "cmd": "set_identity", "args": {"key_b64": key_b64}}));
        let ack = self.wait_for_ack("identity-1", EXIT_BOUND);
        assert_eq!(
            ack["ok"],
            Value::Bool(true),
            "harness: set_identity failed: {ack}"
        );
    }
}

impl Drop for Cli {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn ack_ok(lines: &[Value], id: &str) -> bool {
    lines
        .iter()
        .any(|line| line["kind"] == "ack" && line["id"] == id && line["ok"] == Value::Bool(true))
}

fn acks(lines: &[Value]) -> Vec<Value> {
    lines
        .iter()
        .filter(|line| line["kind"] == "ack")
        .cloned()
        .collect()
}

/// Starts the audio test and returns once its loopback is observably running.
fn start_running_audio_test(cli: &mut Cli) {
    cli.send(json!({"id": "audio-1", "cmd": "audio_test"}));
    cli.wait_for(
        "statistics from the running audio test",
        STARTUP_BOUND,
        |value| value["type"] == "statistics",
        Some("audio-1"),
    );
}

/// Finding `cli-1` (command surface): `handle_command` awaits
/// `audio_test()` inside the one sequential command loop, and the audio test
/// only returns once an `end_call` reaches the backend. Every later command
/// waits in the queue behind it, so the `end_call` and `shutdown` a frontend
/// sends while the test runs are never processed and the process never exits.
#[test]
fn race_audit_cli_audio_test_blocks_end_call_and_shutdown() {
    let mut cli = Cli::spawn();
    cli.bring_to_active();
    start_running_audio_test(&mut cli);

    cli.send(json!({"id": "end-1", "cmd": "end_call"}));
    cli.send(json!({"id": "shutdown-1", "cmd": "shutdown"}));
    let (status, lines) = cli.collect_until_exit(EXIT_BOUND);

    assert!(
        status.as_ref().is_some_and(ExitStatus::success)
            && ack_ok(&lines, "end-1")
            && ack_ok(&lines, "shutdown-1"),
        "BUG cli-1: the end_call and shutdown sent while audio_test ran were never processed, \
         because audio_test blocks the sequential command loop; exit={status:?} acks={:?}",
        acks(&lines)
    );
}

/// Finding `cli-1` (interrupt surface): the same blocked loop never polls
/// `tokio::signal::ctrl_c()`, and installing that handler replaced the default
/// SIGINT termination, so Ctrl-C is ignored for as long as the audio test runs.
#[test]
fn race_audit_cli_sigint_is_ignored_while_audio_test_runs() {
    let mut cli = Cli::spawn();
    cli.bring_to_active();
    start_running_audio_test(&mut cli);

    let pid = cli.child.id().to_string();
    let sent = Command::new("kill")
        .args(["-INT", &pid])
        .status()
        .expect("send SIGINT to telepathy-cli");
    assert!(sent.success(), "harness: kill -INT {pid} failed");
    let (status, _) = cli.collect_until_exit(EXIT_BOUND);

    assert!(
        status.as_ref().is_some_and(ExitStatus::success),
        "BUG cli-1: SIGINT was ignored while audio_test ran; the command loop is parked inside \
         audio_test() and never polls ctrl_c(); exit={status:?}"
    );
}

#[test]
fn audio_test_acks_dispatch_and_reports_completion() {
    let mut cli = Cli::spawn();
    cli.bring_to_active();
    cli.send(json!({"id": "loopback", "cmd": "audio_test"}));
    assert_eq!(cli.wait_for_ack("loopback", EXIT_BOUND)["ok"], true);
    cli.wait_for(
        "statistics from the running loopback",
        STARTUP_BOUND,
        |value| value["type"] == "statistics",
        None,
    );

    cli.send(json!({"id": "overlapping-loopback", "cmd": "audio_test"}));
    assert_eq!(
        cli.wait_for_ack("overlapping-loopback", EXIT_BOUND)["ok"],
        true
    );
    let rejected = cli.wait_for(
        "the overlapping audio test outcome",
        EXIT_BOUND,
        |value| {
            value["type"] == "audio_test_result" && value["request_id"] == "overlapping-loopback"
        },
        None,
    );
    assert_eq!(rejected["ok"], false);
    assert!(
        rejected["error"]
            .as_str()
            .is_some_and(|error| !error.is_empty())
    );

    cli.send(json!({"id": "end-loopback", "cmd": "end_call"}));
    // The completion event and end_call's ack can arrive in either order.
    let completed = cli.wait_for(
        "the stopped audio test outcome",
        EXIT_BOUND,
        |value| value["type"] == "audio_test_result" && value["request_id"] == "loopback",
        Some("end-loopback"),
    );
    assert_eq!(completed["ok"], true);
    assert!(completed.get("error").is_none());

    cli.send(json!({"id": "shutdown-loopback", "cmd": "shutdown"}));
    assert_eq!(
        cli.wait_for_ack("shutdown-loopback", EXIT_BOUND)["ok"],
        true
    );
    assert!(
        cli.collect_until_exit(EXIT_BOUND)
            .0
            .is_some_and(|status| status.success())
    );
}

/// SIGINT with no command running still shuts the manager down before the
/// CLI exits, so peers get a goodbye instead of a dropped connection.
#[test]
fn sigint_while_idle_stops_the_manager_before_exiting() {
    let mut cli = Cli::spawn();
    cli.bring_to_active();

    let pid = cli.child.id().to_string();
    let sent = Command::new("kill")
        .args(["-INT", &pid])
        .status()
        .expect("send SIGINT to telepathy-cli");
    assert!(sent.success(), "harness: kill -INT {pid} failed");
    let (status, lines) = cli.collect_until_exit(EXIT_BOUND);
    let stopped = lines
        .iter()
        .any(|value| value["type"] == "manager_active" && value.get("Stopped").is_some());
    assert!(
        status.as_ref().is_some_and(ExitStatus::success) && stopped,
        "SIGINT while idle must stop the manager and exit; exit={status:?} manager stopped={stopped}"
    );
}

/// C21: shutdown joins a room controller whose audio input callback is parked.
#[test]
fn sigint_interrupts_shutdown_while_audio_input_is_parked() {
    let mut cli = Cli::spawn();
    cli.bring_to_active();
    cli.send(
        json!({"id": "stall-1", "cmd": "stall_callback", "args": {"kind": "audio_input_open"}}),
    );
    assert_eq!(cli.wait_for_ack("stall-1", EXIT_BOUND)["ok"], true);
    cli.send(json!({"id": "join-1", "cmd": "join_room", "args": {"members": [], "wait": false}}));
    cli.wait_for(
        "the room controller parking in audio input setup",
        EXIT_BOUND,
        |value| value["type"] == "callback_stalled" && value["callback"] == "audio_input_open",
        Some("join-1"),
    );

    cli.send(json!({"id": "shutdown-1", "cmd": "shutdown"}));
    cli.wait_for(
        "the manager stopping during shutdown",
        EXIT_BOUND,
        |value| value["type"] == "manager_active" && value.get("Stopped").is_some(),
        Some("shutdown-1"),
    );

    let pid = cli.child.id().to_string();
    let sent = Command::new("kill")
        .args(["-INT", &pid])
        .status()
        .expect("send SIGINT to telepathy-cli");
    assert!(sent.success(), "harness: kill -INT {pid} failed");
    let (status, lines) = cli.collect_until_exit(EXIT_BOUND);
    assert!(
        status.as_ref().is_some_and(ExitStatus::success) && !ack_ok(&lines, "shutdown-1"),
        "BUG C21: SIGINT did not interrupt shutdown with audio input parked; \
         exit={status:?} acks={:?}",
        acks(&lines)
    );
}

/// Finding `facade-2` at the CLI surface: `restart_manager` before the
/// manager was ever started waits for a revision nobody applies, with none of
/// the bounds the other runtime-dependent commands carry. Every later command,
/// including `shutdown`, stays queued behind it.
#[test]
fn race_audit_cli_restart_manager_before_first_start_never_answers() {
    let mut cli = Cli::spawn();
    cli.wait_for(
        "the ready event",
        EXIT_BOUND,
        |value| value["type"] == "ready",
        None,
    );
    cli.set_identity();

    cli.send(json!({"id": "restart-1", "cmd": "restart_manager"}));
    let restart = cli.ack_within("restart-1", Duration::from_secs(5));
    cli.send(json!({"id": "shutdown-1", "cmd": "shutdown"}));
    let (status, lines) = cli.collect_until_exit(Duration::from_secs(5));
    let shutdown_acked = ack_ok(&lines, "shutdown-1");

    assert!(
        restart.is_some() && status.as_ref().is_some_and(ExitStatus::success),
        "BUG facade-2: restart_manager before the first start_manager never answers (an unbounded \
         wait on a revision nobody applies) and every later command queues behind it; \
         restart ack={restart:?} shutdown acked={shutdown_acked} exit={status:?}"
    );
}
