//! Process-level contract the system-test harness relies on: once `shutdown`
//! is acknowledged the CLI exits on its own, even though the frontend (the
//! harness) keeps stdin open while it waits for the exit.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn exits_after_shutdown_ack_while_stdin_stays_open() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_telepathy-cli"))
        .arg("--system-test-audio")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn telepathy-cli");

    let mut stdin = child.stdin.take().expect("stdin");
    writeln!(stdin, r#"{{"id":"shutdown-7f3a","cmd":"shutdown"}}"#).expect("write shutdown");
    stdin.flush().expect("flush");

    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let mut acked = false;
    let mut line = String::new();
    while stdout.read_line(&mut line).expect("read stdout") > 0 {
        if line.contains(r#""kind":"ack""#) && line.contains("shutdown-7f3a") {
            assert!(line.contains(r#""ok":true"#), "shutdown ack failed: {line}");
            acked = true;
            break;
        }
        line.clear();
    }
    assert!(acked, "stdout closed before the shutdown ack");

    // `stdin` is still open here.
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll child") {
            break Some(status);
        }
        if Instant::now() >= deadline {
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    drop(stdin);

    let status = status.expect("telepathy-cli kept running for 5 s after acking shutdown");
    assert!(status.success(), "telepathy-cli exited with {status}");
}
