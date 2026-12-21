//! 2026-12-18 network race audit, second wave, CLI scope (`cli-system-2`).
//!
//! See docs/findings/2026-12-18-network-race-audit/cli-system-2.md for the
//! findings these tests recreate. Every test here FAILS on the current code.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

const STARTUP_BOUND: Duration = Duration::from_secs(30);
const REPLY_BOUND: Duration = Duration::from_secs(5);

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

    /// Reads output until `predicate` holds.
    fn wait_for(&self, what: &str, bound: Duration, predicate: impl Fn(&Value) -> bool) -> Value {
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

    /// Collects every output line for `bound` and returns them with the
    /// request ids that were answered by an `ack` or `result` line.
    fn collect_replies(&self, bound: Duration) -> (Vec<String>, Vec<Value>) {
        let deadline = Instant::now() + bound;
        let mut answered = Vec::new();
        let mut seen = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match self.lines.recv_timeout(remaining) {
                Ok(line) => {
                    let value = Self::parse(&line);
                    if matches!(value["kind"].as_str(), Some("ack" | "result"))
                        && let Some(id) = value["id"].as_str()
                    {
                        answered.push(id.to_string());
                    }
                    seen.push(value);
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        (answered, seen)
    }

    fn wait_for_ready(&self) {
        self.wait_for("the ready event", STARTUP_BOUND, |value| {
            value["type"] == "ready"
        });
    }

    fn shutdown(&mut self) {
        self.send(json!({"id": "shutdown-1", "cmd": "shutdown"}));
        self.wait_for("the shutdown ack", STARTUP_BOUND, |value| {
            value["kind"] == "ack" && value["id"] == "shutdown-1"
        });
        let deadline = Instant::now() + STARTUP_BOUND;
        loop {
            match self.child.try_wait().expect("poll telepathy-cli") {
                Some(status) => {
                    assert!(status.success(), "telepathy-cli exited with {status}");
                    break;
                }
                None if Instant::now() >= deadline => {
                    self.child.kill().expect("kill telepathy-cli");
                    self.child.wait().expect("reap telepathy-cli");
                    panic!("harness: telepathy-cli did not exit after acking shutdown");
                }
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }
}

impl Drop for Cli {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Finding `cli-2-1`: a command that carries a request id but fails to
/// deserialize (a missing or mistyped argument, an unknown command) is answered
/// only with an `error` event whose `id` is `null`. Nothing on stdout names the
/// request id, so a frontend awaiting the reply to that command waits forever.
/// Every other rejected command (`set_identity` with bad base64, an unknown
/// `contact_id`) answers with a failed `ack` carrying the id.
#[test]
fn race_audit_cli_2_malformed_command_is_never_answered_by_id() {
    let mut cli = Cli::spawn();
    cli.wait_for_ready();

    // Required `attachments` field missing.
    cli.send(
        json!({"id": "chat-1", "cmd": "send_chat", "args": {"contact_id": "bob", "text": "hi"}}),
    );
    // Argument with the wrong type.
    cli.send(json!({"id": "muted-1", "cmd": "set_muted", "args": {"value": "yes"}}));
    // Unknown command.
    cli.send(json!({"id": "unknown-1", "cmd": "no_such_command"}));

    let (answered, seen) = cli.collect_replies(REPLY_BOUND);
    let missing: Vec<&str> = ["chat-1", "muted-1", "unknown-1"]
        .into_iter()
        .filter(|id| !answered.iter().any(|a| a == id))
        .collect();

    assert!(
        missing.is_empty(),
        "BUG cli-2-1: a malformed command is never answered by its request id; expected an ack \
         (ok:false) or a result carrying the id for every command that carries one, observed \
         only error events with id null for {missing:?}; answered={answered:?} output={seen:?}"
    );
    cli.shutdown();
}
