use base64::Engine;
use iroh_relay::server::{RelayConfig, RelayUrls, Server, ServerConfig};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};
use tokio::runtime::{Builder, Runtime};

pub(crate) const COMMAND_BOUND: Duration = Duration::from_secs(10);
pub(crate) const STARTUP_BOUND: Duration = Duration::from_secs(30);
/// A malformed command is rejected locally, so a correct CLI answers at once.
pub(crate) const REPLY_BOUND: Duration = Duration::from_secs(5);

pub(crate) struct Cli {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    _relay: Server,
    _relay_runtime: Runtime,
}

impl Cli {
    pub(crate) fn spawn() -> Self {
        Self::from_command(Self::command())
    }

    pub(crate) fn command() -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_telepathy-cli"));
        command.arg("--system-test-audio");
        command
    }

    pub(crate) fn from_command(mut command: Command) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind the relay");
        let mut relay = RelayConfig::from_http_listener(listener).expect("configure the relay");
        let url = format!("http://{}", relay.http_bind_addr);
        // The CLI requires a relay that can name its own URL in the handshake.
        relay.relay_urls = Some(RelayUrls::new([url.parse().unwrap()]).expect("relay URL"));
        let mut config = ServerConfig::default();
        config.relay = Some(relay);
        let relay_runtime = Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("build the relay runtime");
        let relay = relay_runtime
            .block_on(Server::spawn(config))
            .expect("start the relay");

        // Use OS-assigned ports and keep discovery traffic on loopback.
        let mut child = command
            .env_remove("TELEPATHY_LISTEN_PORT")
            .env_remove("TELEPATHY_BIND_ADDRESSES")
            .args(["--bind-address", "127.0.0.1", "--listen-port", "0"])
            .args(["--relay-url", &url, "--pkarr-relay", &url])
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
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            stdin,
            lines,
            _relay: relay,
            _relay_runtime: relay_runtime,
        }
    }

    pub(crate) fn send(&mut self, command: Value) {
        writeln!(self.stdin, "{command}").expect("write command");
        self.stdin.flush().expect("flush command");
    }

    /// Writes `bytes` as they are, without a line ending.
    pub(crate) fn send_bytes(&mut self, bytes: &[u8]) {
        self.stdin.write_all(bytes).expect("write bytes");
        self.stdin.flush().expect("flush bytes");
    }

    /// The most memory the CLI has held at once, in KiB.
    #[cfg(target_os = "linux")]
    pub(crate) fn peak_memory_kib(&self) -> u64 {
        let status = std::fs::read_to_string(format!("/proc/{}/status", self.child.id()))
            .expect("read the CLI's process status");
        status
            .lines()
            .find_map(|line| line.strip_prefix("VmHWM:"))
            .and_then(|value| value.trim().strip_suffix("kB"))
            .and_then(|value| value.trim().parse().ok())
            .expect("the process status has a peak memory line")
    }

    fn parse(line: &str) -> Value {
        serde_json::from_str(line)
            .unwrap_or_else(|error| panic!("CLI printed non-JSON output {line:?}: {error}"))
    }

    pub(crate) fn wait_for(
        &self,
        what: &str,
        bound: Duration,
        predicate: impl Fn(&Value) -> bool,
    ) -> Value {
        self.wait_for_unless_rejected(what, bound, None, predicate)
    }

    /// Fails early when the command `rejected_id` is rejected, because the setup the
    /// test relies on did not happen then.
    pub(crate) fn wait_for_unless_rejected(
        &self,
        what: &str,
        bound: Duration,
        rejected_id: Option<&str>,
        predicate: impl Fn(&Value) -> bool,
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
                    if let Some(id) = rejected_id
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

    pub(crate) fn wait_for_ack(&self, id: &str, bound: Duration) -> Value {
        self.wait_for(&format!("the ack for {id}"), bound, |value| {
            value["kind"] == "ack" && value["id"] == id
        })
    }

    pub(crate) fn ack_within(&self, id: &str, bound: Duration) -> Option<Value> {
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
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    pub(crate) fn command_ok(&mut self, command: Value) {
        let id = command["id"].as_str().expect("command id").to_string();
        self.send(command);
        let ack = self.wait_for_ack(&id, COMMAND_BOUND);
        assert_eq!(ack["ok"], true, "harness: {id} failed: {ack}");
    }

    /// Returns the request ids answered within `bound` and every output line.
    pub(crate) fn collect_replies(&self, bound: Duration) -> (Vec<String>, Vec<Value>) {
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
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
            }
        }
        (answered, seen)
    }

    pub(crate) fn collect_until_exit(
        &mut self,
        bound: Duration,
    ) -> (Option<ExitStatus>, Vec<Value>) {
        let deadline = Instant::now() + bound;
        let mut seen = Vec::new();
        loop {
            while let Ok(line) = self.lines.try_recv() {
                if let Ok(value) = serde_json::from_str(&line) {
                    seen.push(value);
                }
            }
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    // The reader thread may still hold the last lines: read
                    // through its EOF, which disconnects the channel.
                    while let Ok(line) = self.lines.recv_timeout(COMMAND_BOUND) {
                        if let Ok(value) = serde_json::from_str(&line) {
                            seen.push(value);
                        }
                    }
                    return (Some(status), seen);
                }
                Ok(None) if Instant::now() >= deadline => return (None, seen),
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(error) => panic!("poll telepathy-cli: {error}"),
            }
        }
    }

    pub(crate) fn wait_for_exit(&mut self) -> ExitStatus {
        self.child.wait().expect("wait for telepathy-cli")
    }

    pub(crate) fn wait_for_ready(&self) {
        self.wait_for("the ready event", STARTUP_BOUND, |value| {
            value["type"] == "ready"
        });
    }

    pub(crate) fn set_identity(&mut self) {
        let mut key = [0_u8; 32];
        key[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        key[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        let key_b64 = base64::engine::general_purpose::STANDARD.encode(key);
        self.command_ok(
            json!({"id": "identity-1", "cmd": "set_identity", "args": {"key_b64": key_b64}}),
        );
    }

    pub(crate) fn bring_to_active(&mut self) {
        self.wait_for_ready();
        self.set_identity();
        self.command_ok(json!({"id": "start-1", "cmd": "start_manager"}));
        self.wait_for("the manager reaching Active", STARTUP_BOUND, |value| {
            value["type"] == "manager_active" && value.get("Active").is_some()
        });
    }

    pub(crate) fn interrupt(&self) {
        let pid = self.child.id().to_string();
        let sent = std::process::Command::new("kill")
            .args(["-INT", &pid])
            .status()
            .expect("send SIGINT to telepathy-cli");
        assert!(sent.success(), "harness: kill -INT {pid} failed");
    }

    pub(crate) fn shutdown(mut self) {
        self.command_ok(json!({"id": "shutdown-1", "cmd": "shutdown"}));
        let (status, _) = self.collect_until_exit(COMMAND_BOUND);
        let status = status.expect("harness: telepathy-cli did not exit after acking shutdown");
        assert!(status.success(), "telepathy-cli exited with {status}");
    }
}

impl Drop for Cli {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) fn ack_ok(lines: &[Value], id: &str) -> bool {
    lines
        .iter()
        .any(|line| line["kind"] == "ack" && line["id"] == id && line["ok"] == Value::Bool(true))
}

pub(crate) fn acks(lines: &[Value]) -> Vec<Value> {
    lines
        .iter()
        .filter(|line| line["kind"] == "ack")
        .cloned()
        .collect()
}

pub(crate) fn start_running_audio_test(cli: &mut Cli) {
    cli.send(json!({"id": "audio-1", "cmd": "audio_test"}));
    cli.wait_for_unless_rejected(
        "statistics from the running audio test",
        STARTUP_BOUND,
        Some("audio-1"),
        |value| value["type"] == "statistics",
    );
}
