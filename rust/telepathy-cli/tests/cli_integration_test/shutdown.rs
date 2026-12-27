//! The system-test harness relies on the process exiting on its own, with stdin still
//! open, once it acknowledged `shutdown`.

use crate::harness::{COMMAND_BOUND, Cli, ack_ok, acks};
use serde_json::json;
use std::process::ExitStatus;
use std::time::Duration;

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
