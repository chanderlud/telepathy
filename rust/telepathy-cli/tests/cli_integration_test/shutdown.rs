//! The system-test harness relies on the process exiting on its own, with stdin still
//! open, once it acknowledged `shutdown`.

use crate::harness::{COMMAND_BOUND, Cli, ack_ok, acks};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// More than a pipe and the CLI's own buffer hold together.
const UNREAD_COMMANDS: usize = 5_000;

#[test]
fn exits_after_shutdown_ack_while_stdin_stays_open() {
    let mut cli = Cli::spawn();
    cli.send(json!({"id": "shutdown-7f3a", "cmd": "shutdown"}));
    let ack = cli.wait_for_ack("shutdown-7f3a", COMMAND_BOUND);
    assert_eq!(ack["ok"], true, "shutdown ack failed: {ack}");

    let (status, _) = cli.collect_until_exit(Duration::from_secs(5));
    let status = status.expect("telepathy-cli kept running for 5 s after acking shutdown");
    assert!(status.success(), "telepathy-cli exited with {status}");
}

/// Peers then get a goodbye instead of a dropped connection.
#[test]
fn sigint_while_idle_stops_the_manager_before_exiting() {
    let mut cli = Cli::spawn();
    cli.bring_to_active();

    cli.interrupt();
    let (status, lines) = cli.collect_until_exit(COMMAND_BOUND);
    let stopped = lines
        .iter()
        .any(|value| value["type"] == "manager_active" && value.get("Stopped").is_some());
    assert!(
        status.as_ref().is_some_and(ExitStatus::success) && stopped,
        "SIGINT while idle must stop the manager and exit; exit={status:?} manager stopped={stopped}"
    );
}

/// Installing the `ctrl_c` handler replaces the default SIGINT termination, so the CLI
/// must poll it while a command runs.
#[test]
fn race_audit_cli_sigint_is_ignored_while_audio_test_runs() {
    let mut cli = Cli::spawn();
    cli.bring_to_active();
    crate::commands::start_running_audio_test(&mut cli);

    cli.interrupt();
    let (status, _) = cli.collect_until_exit(COMMAND_BOUND);

    assert!(
        status.as_ref().is_some_and(ExitStatus::success),
        "BUG cli-1: SIGINT was ignored while audio_test ran; the command loop is parked inside \
         audio_test() and never polls ctrl_c(); exit={status:?}"
    );
}

#[test]
fn sigint_interrupts_shutdown_while_audio_input_is_parked() {
    let mut cli = Cli::spawn();
    cli.bring_to_active();
    cli.command_ok(
        json!({"id": "stall-1", "cmd": "stall_callback", "args": {"kind": "audio_input_open"}}),
    );
    cli.send(json!({"id": "join-1", "cmd": "join_room", "args": {"members": [], "wait": false}}));
    cli.wait_for_unless_rejected(
        "the room controller parking in audio input setup",
        COMMAND_BOUND,
        Some("join-1"),
        |value| value["type"] == "callback_stalled" && value["callback"] == "audio_input_open",
    );

    cli.send(json!({"id": "shutdown-1", "cmd": "shutdown"}));
    cli.wait_for_unless_rejected(
        "the manager stopping during shutdown",
        COMMAND_BOUND,
        Some("shutdown-1"),
        |value| value["type"] == "manager_active" && value.get("Stopped").is_some(),
    );

    cli.interrupt();
    let (status, lines) = cli.collect_until_exit(COMMAND_BOUND);
    assert!(
        status.as_ref().is_some_and(ExitStatus::success) && !ack_ok(&lines, "shutdown-1"),
        "BUG C21: SIGINT did not interrupt shutdown with audio input parked; \
         exit={status:?} acks={:?}",
        acks(&lines)
    );
}

/// Nobody can read a reply any more, so a CLI that kept running would hold its calls
/// and the microphone with no way to see them.
#[test]
fn closed_stdout_ends_the_cli_while_stdin_stays_open() {
    let mut child = Cli::command()
        .args(["--bind-address", "127.0.0.1", "--listen-port", "0"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn telepathy-cli");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let mut ready = String::new();
    stdout.read_line(&mut ready).expect("read the ready event");
    assert!(
        ready.contains("\"ready\""),
        "unexpected first line: {ready}"
    );
    drop(stdout);

    // The reply to this command is the first line that cannot be written.
    writeln!(
        stdin,
        "{}",
        json!({"id": "devices-unread", "cmd": "list_devices"})
    )
    .expect("write command");
    let status = exit_within(&mut child, COMMAND_BOUND);
    let _ = child.kill();
    let _ = child.wait();
    drop(stdin);
    assert_eq!(
        status.and_then(|status| status.code()),
        Some(1),
        "the CLI must stop and report the lost output; exit={status:?}"
    );
}

/// The run loop has ended by then, and the write that waits for the reader would also
/// hold the runtime open.
#[test]
fn sigint_ends_a_shutdown_that_waits_for_a_reader() {
    let (mut child, mut stdin, stdout) = spawn_with_unread_replies();
    send_shutdown(&mut stdin);
    assert_eq!(
        exit_within(&mut child, Duration::from_secs(1)),
        None,
        "harness: the replies fit into the pipe"
    );

    interrupt(&child);
    let status = exit_within(&mut child, COMMAND_BOUND);
    let _ = child.kill();
    let _ = child.wait();
    drop((stdin, stdout));
    assert_eq!(
        status.and_then(|status| status.code()),
        Some(1),
        "SIGINT must end the CLI and report the lost output; exit={status:?}"
    );
}

#[test]
fn a_second_sigint_ends_a_running_cli_whose_output_nobody_reads() {
    let (mut child, stdin, stdout) = spawn_with_unread_replies();

    interrupt(&child);
    let after_one = exit_within(&mut child, Duration::from_secs(1));
    interrupt(&child);
    let status = exit_within(&mut child, COMMAND_BOUND);
    let _ = child.kill();
    let _ = child.wait();
    drop((stdin, stdout));
    assert_eq!(after_one, None, "a slow reader can still take the output");
    assert_eq!(
        status.and_then(|status| status.code()),
        Some(1),
        "exit={status:?}"
    );
}

#[test]
fn a_slow_reader_gets_every_reply_after_shutdown() {
    let (mut child, mut stdin, stdout) = spawn_with_unread_replies();
    send_shutdown(&mut stdin);
    assert_eq!(
        exit_within(&mut child, Duration::from_secs(1)),
        None,
        "harness: the replies fit into the pipe"
    );

    let answered = stdout
        .lines()
        .map(|line| serde_json::from_str::<Value>(&line.expect("read a reply")).expect("JSON"))
        .filter(|line| line["kind"] == "result" || line["kind"] == "ack")
        .map(|line| line["id"].as_str().expect("reply id").to_string())
        .collect::<Vec<_>>();
    let status = exit_within(&mut child, COMMAND_BOUND);
    let _ = child.kill();
    let _ = child.wait();
    drop(stdin);

    let mut expected = (0..UNREAD_COMMANDS)
        .map(|index| format!("devices-{index}"))
        .collect::<Vec<_>>();
    expected.push("shutdown-unread".to_string());
    assert_eq!(answered.len(), expected.len());
    assert_eq!(answered, expected);
    assert!(
        status.is_some_and(|status| status.success()),
        "exit={status:?}"
    );
}

/// A CLI with more replies to write than its stdout takes unread.
fn spawn_with_unread_replies() -> (Child, ChildStdin, BufReader<ChildStdout>) {
    let mut child = Cli::command()
        .args(["--bind-address", "127.0.0.1", "--listen-port", "0"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn telepathy-cli");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let mut ready = String::new();
    stdout.read_line(&mut ready).expect("read the ready event");
    for index in 0..UNREAD_COMMANDS {
        writeln!(
            stdin,
            "{}",
            json!({"id": format!("devices-{index}"), "cmd": "list_devices"})
        )
        .expect("write command");
    }
    (child, stdin, stdout)
}

fn send_shutdown(stdin: &mut ChildStdin) {
    writeln!(
        stdin,
        "{}",
        json!({"id": "shutdown-unread", "cmd": "shutdown"})
    )
    .expect("write command");
}

fn exit_within(child: &mut Child, bound: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + bound;
    loop {
        match child.try_wait().expect("poll telepathy-cli") {
            Some(status) => return Some(status),
            None if Instant::now() >= deadline => return None,
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

fn interrupt(child: &Child) {
    let sent = std::process::Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("send SIGINT to telepathy-cli");
    assert!(sent.success(), "harness: kill -INT failed");
}
