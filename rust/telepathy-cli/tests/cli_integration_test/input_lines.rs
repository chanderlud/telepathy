//! Command lines that are malformed, too long, not UTF-8 or cut off. The
//! `race_audit_cli_2_*` test recreates a finding from
//! docs/findings/2026-12-18-network-race-audit/cli-system-2.md.

use crate::harness::{COMMAND_BOUND, Cli, REPLY_BOUND};
use serde_json::{Value, json};
use std::process::ExitStatus;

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

#[test]
fn a_command_without_arguments_takes_an_empty_args_object() {
    let mut cli = Cli::spawn();
    cli.wait_for_ready();

    for (id, command) in [
        (
            "devices-empty-args",
            json!({"id": "devices-empty-args", "cmd": "list_devices", "args": {}}),
        ),
        (
            "devices-no-args",
            json!({"id": "devices-no-args", "cmd": "list_devices"}),
        ),
    ] {
        cli.send(command);
        let reply = cli.wait_for("the list_devices reply", REPLY_BOUND, |value| {
            value["id"] == id
        });
        assert_eq!(reply["kind"], "result", "{id} was refused: {reply}");
    }

    // Arguments a command does not take, and missing ones, are still refused.
    cli.send(json!({"id": "devices-extra", "cmd": "list_devices", "args": {"verbose": true}}));
    assert_eq!(cli.wait_for_ack("devices-extra", REPLY_BOUND)["ok"], false);
    cli.send(json!({"id": "muted-empty", "cmd": "set_muted", "args": {}}));
    let refused = cli.wait_for_ack("muted-empty", REPLY_BOUND);
    assert_eq!(refused["ok"], false);
    assert!(
        refused["error"]
            .as_str()
            .is_some_and(|error| error.contains("missing field `value`")),
        "the error names the missing argument: {refused}"
    );
    // Every argument of cancel_join is optional, so its empty object is its own.
    cli.send(json!({"id": "cancel-none", "cmd": "cancel_join", "args": {}}));
    let nothing_to_cancel = cli.wait_for_ack("cancel-none", REPLY_BOUND);
    assert_eq!(
        nothing_to_cancel["error"],
        "no join_room in flight to cancel"
    );

    cli.send(json!({"id": "shutdown-empty-args", "cmd": "shutdown", "args": {}}));
    let ack = cli.wait_for_ack("shutdown-empty-args", COMMAND_BOUND);
    assert_eq!(ack["ok"], true, "shutdown was refused: {ack}");
    let (status, _) = cli.collect_until_exit(COMMAND_BOUND);
    assert!(status.as_ref().is_some_and(ExitStatus::success));
}

#[test]
fn a_line_that_is_not_utf8_is_refused_and_the_next_command_runs() {
    let mut cli = Cli::spawn();
    cli.wait_for_ready();

    // A Latin-1 "é" inside an otherwise valid command.
    cli.send_bytes(b"{\"id\":\"caf\xe9\",\"cmd\":\"list_devices\"}\n");
    cli.send(json!({"id": "devices-after-bad-line", "cmd": "list_devices"}));

    let refused = cli.wait_for("the error for the bad line", REPLY_BOUND, |value| {
        value["type"] == "error"
    });
    assert!(
        refused["message"]
            .as_str()
            .is_some_and(|message| message.contains("UTF-8")),
        "the error names the encoding: {refused}"
    );
    assert_eq!(refused["id"], Value::Null);
    let reply = cli.wait_for("the reply after the bad line", REPLY_BOUND, |value| {
        value["id"] == "devices-after-bad-line"
    });
    assert_eq!(reply["kind"], "result", "the next command failed: {reply}");
    cli.shutdown();
}

#[test]
#[cfg(target_os = "linux")]
fn a_line_over_the_length_limit_is_refused_without_being_kept() {
    const LINE_MEBIBYTES: u64 = 192;
    let mut cli = Cli::spawn();
    cli.wait_for_ready();

    // A chat of the largest size the core sends is a line of under 11 MiB.
    let text = "é".repeat(5 * 1024 * 1024);
    cli.send(json!({
        "id": "chat-of-10-mib",
        "cmd": "send_chat",
        "args": {"contact_id": "nobody", "text": text, "attachments": []},
    }));
    let read = cli.wait_for_ack("chat-of-10-mib", COMMAND_BOUND);
    assert_eq!(read["error"], "unknown contact_id: nobody");

    let mebibyte = vec![b'a'; 1024 * 1024];
    for _ in 0..LINE_MEBIBYTES {
        cli.send_bytes(&mebibyte);
    }
    cli.send_bytes(b"\n");
    cli.send(json!({"id": "devices-after-long-line", "cmd": "list_devices"}));

    let refused = cli.wait_for("the error for the long line", COMMAND_BOUND, |value| {
        value["type"] == "error"
    });
    assert!(
        refused["message"]
            .as_str()
            .is_some_and(|message| message.contains("longer than")),
        "the error names the limit: {refused}"
    );
    let reply = cli.wait_for("the reply after the long line", COMMAND_BOUND, |value| {
        value["id"] == "devices-after-long-line"
    });
    assert_eq!(reply["kind"], "result", "the next command failed: {reply}");
    let peak = cli.peak_memory_kib();
    assert!(
        peak < LINE_MEBIBYTES * 1024 / 2,
        "the CLI held {peak} KiB while reading a {LINE_MEBIBYTES} MiB line"
    );
    cli.shutdown();
}

#[test]
#[cfg(unix)]
fn stdin_read_error_is_reported_and_ends_the_input() {
    // Reading a directory fails.
    let directory = std::fs::File::open(".").expect("open the current directory");
    let output = Cli::command()
        .args(["--bind-address", "127.0.0.1", "--listen-port", "0"])
        .stdin(directory)
        .stderr(std::process::Stdio::null())
        .output()
        .expect("run telepathy-cli");

    let lines: Vec<Value> = String::from_utf8(output.stdout)
        .expect("UTF-8 output")
        .lines()
        .map(|line| serde_json::from_str(line).expect("a JSON line"))
        .collect();
    assert!(output.status.success(), "exit: {}", output.status);
    assert_eq!(lines.len(), 2, "unexpected output: {lines:?}");
    assert_eq!(lines[0]["type"], "ready");
    assert_eq!(lines[1]["type"], "error");
    assert!(
        lines[1]["message"]
            .as_str()
            .is_some_and(|message| message.starts_with("stdin read error: ")),
        "unexpected error: {}",
        lines[1]
    );
}
