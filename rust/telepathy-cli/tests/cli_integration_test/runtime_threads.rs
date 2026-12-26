//! The CLI runtime's thread budget: system tests run dozens of CLIs in one
//! container, so each one keeps a small fixed set of threads, and the smaller
//! pool must still make progress while a stall parks a call on a worker.

use crate::harness::{COMMAND_BOUND, Cli, STARTUP_BOUND};
use serde_json::json;

/// A CLI on the loopback address with the default worker count unless
/// `extra_args` set one.
fn spawn(extra_args: &[&str]) -> Cli {
    let mut command = Cli::command();
    command
        .args(extra_args)
        .env_remove("TELEPATHY_CLI_WORKER_THREADS");
    Cli::from_command(command)
}

/// A parked audio stall blocks the worker that called the audio host. With a
/// single worker, the stall must still hand the runtime on: the command loop
/// keeps answering, and releasing the stall lets the parked call finish.
#[test]
fn parked_audio_input_does_not_starve_a_one_worker_runtime() {
    let mut cli = spawn(&["--worker-threads", "1"]);
    cli.bring_to_active();
    cli.command_ok(
        json!({"id": "stall", "cmd": "stall_callback", "args": {"kind": "audio_input_open"}}),
    );
    cli.command_ok(json!({"id": "loopback", "cmd": "audio_test"}));
    cli.wait_for(
        "the audio test parking in open_input",
        COMMAND_BOUND,
        |value| value["type"] == "callback_stalled" && value["callback"] == "audio_input_open",
    );

    // list_devices runs on the sequential command loop, a runtime task.
    cli.send(json!({"id": "devices-while-parked", "cmd": "list_devices"}));
    let devices = cli.wait_for(
        "list_devices while audio input is parked",
        COMMAND_BOUND,
        |value| value["id"] == "devices-while-parked",
    );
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
    let result = cli.wait_for("the audio test result", COMMAND_BOUND, |value| {
        value["type"] == "audio_test_result" && value["request_id"] == "loopback"
    });
    assert_eq!(result["ok"], true, "audio test failed: {result}");
    cli.shutdown();
}

#[test]
fn invalid_worker_threads_is_a_startup_failure() {
    let mut cli = spawn(&["--worker-threads", "0"]);
    let error = cli.wait_for("the startup error", COMMAND_BOUND, |value| {
        value["type"] == "error"
    });
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|message| message.contains("--worker-threads: 0")),
        "unexpected startup error: {error}"
    );
    let status = cli.wait_for_exit();
    assert!(!status.success());
}
