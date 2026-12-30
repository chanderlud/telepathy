use crate::harness::{COMMAND_BOUND, Cli, STARTUP_BOUND};
use serde_json::json;
use std::process::Stdio;

fn spawn(extra_args: &[&str]) -> Cli {
    let mut command = Cli::command();
    command
        .args(extra_args)
        .env_remove("TELEPATHY_CLI_WORKER_THREADS");
    Cli::from_command(command)
}

/// The stall parks the core's device thread, and the only worker goes on with commands.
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

/// Exit code 101 is a panic, which the system tests read as a task limit.
#[test]
fn startup_failure_with_a_closed_stdout_exits_with_the_failure_code() {
    let (reader, writer) = std::io::pipe().expect("create a pipe");
    drop(reader);
    let status = Cli::command()
        .arg("--listen-port")
        .arg("seventy thousand")
        .stdin(Stdio::null())
        .stdout(writer)
        .stderr(Stdio::null())
        .status()
        .expect("run telepathy-cli");
    assert_eq!(status.code(), Some(1));
}
