//! The `race_audit_cli_*` tests recreate findings from
//! docs/findings/2026-12-18-network-race-audit/ (cli-system.md and cli-system-2.md).

use crate::harness::{COMMAND_BOUND, Cli, STARTUP_BOUND, ack_ok, acks};
use serde_json::{Value, json};
use std::process::ExitStatus;
use std::time::Duration;

/// A malformed command is rejected locally, so a correct CLI answers at once.
const REPLY_BOUND: Duration = Duration::from_secs(5);

pub(crate) fn start_running_audio_test(cli: &mut Cli) {
    cli.send(json!({"id": "audio-1", "cmd": "audio_test"}));
    cli.wait_for_unless_rejected(
        "statistics from the running audio test",
        STARTUP_BOUND,
        Some("audio-1"),
        |value| value["type"] == "statistics",
    );
}

#[test]
fn race_audit_cli_audio_test_blocks_end_call_and_shutdown() {
    let mut cli = Cli::spawn();
    cli.bring_to_active();
    start_running_audio_test(&mut cli);

    cli.send(json!({"id": "end-1", "cmd": "end_call"}));
    cli.send(json!({"id": "shutdown-1", "cmd": "shutdown"}));
    let (status, lines) = cli.collect_until_exit(COMMAND_BOUND);

    assert!(
        status.as_ref().is_some_and(ExitStatus::success)
            && ack_ok(&lines, "end-1")
            && ack_ok(&lines, "shutdown-1"),
        "BUG cli-1: the end_call and shutdown sent while audio_test ran were never processed, \
         because audio_test blocks the sequential command loop; exit={status:?} acks={:?}",
        acks(&lines)
    );
}

#[test]
fn audio_test_acks_dispatch_and_reports_completion() {
    let mut cli = Cli::spawn();
    cli.bring_to_active();
    cli.command_ok(json!({"id": "loopback", "cmd": "audio_test"}));
    cli.wait_for(
        "statistics from the running loopback",
        STARTUP_BOUND,
        |value| value["type"] == "statistics",
    );

    cli.command_ok(json!({"id": "overlapping-loopback", "cmd": "audio_test"}));
    let rejected = cli.wait_for(
        "the overlapping audio test outcome",
        COMMAND_BOUND,
        |value| {
            value["type"] == "audio_test_result" && value["request_id"] == "overlapping-loopback"
        },
    );
    assert_eq!(rejected["ok"], false);
    assert!(
        rejected["error"]
            .as_str()
            .is_some_and(|error| !error.is_empty())
    );

    cli.send(json!({"id": "end-loopback", "cmd": "end_call"}));
    // The completion event and end_call's ack can arrive in either order.
    let completed = cli.wait_for_unless_rejected(
        "the stopped audio test outcome",
        COMMAND_BOUND,
        Some("end-loopback"),
        |value| value["type"] == "audio_test_result" && value["request_id"] == "loopback",
    );
    assert_eq!(completed["ok"], true);
    assert!(completed.get("error").is_none());

    cli.shutdown();
}

#[test]
fn race_audit_cli_restart_manager_before_first_start_never_answers() {
    let mut cli = Cli::spawn();
    cli.wait_for_ready();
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
fn a_second_contact_for_the_same_peer_is_refused() {
    let peer_id = "00dc1af0458067c2620394851aaf0f196153809a1577ab45600b131254928943";
    let contact = |request: &str, id: &str, nickname: &str| {
        json!({
            "id": request,
            "cmd": "add_contact",
            "args": {"id": id, "nickname": nickname, "peer_id": peer_id},
        })
    };
    let mut cli = Cli::spawn();
    cli.wait_for_ready();
    cli.command_ok(contact("add-1", "zoë", "Zoë Hernández"));

    cli.send(contact("alias-1", "zoë-phone", "Zoë (phone)"));
    let refused = cli.wait_for_ack("alias-1", COMMAND_BOUND);
    assert_eq!(refused["ok"], false);
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("zoë"),
        "the error names the contact: {error}"
    );
    cli.send(json!({"id": "remove-alias", "cmd": "remove_contact", "args": {"id": "zoë-phone"}}));
    assert_eq!(cli.wait_for_ack("remove-alias", COMMAND_BOUND)["ok"], false);

    // The same ID updates its contact, and a removed contact makes room for another ID.
    cli.command_ok(contact("rename-1", "zoë", "Zoë H."));
    cli.command_ok(json!({"id": "remove-1", "cmd": "remove_contact", "args": {"id": "zoë"}}));
    cli.command_ok(contact("add-2", "zoë-phone", "Zoë (phone)"));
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
fn frontend_fault_commands_check_their_contact_and_their_prompt() {
    let mut cli = Cli::spawn();
    cli.wait_for_ready();
    cli.command_ok(json!({
        "id": "add-bob",
        "cmd": "add_contact",
        "args": {
            "id": "bob",
            "nickname": "Bob 🎧",
            "peer_id": "5a1f11ff1b2d254f0da4a8902b93356f5cea041fdd89c662adb9ccdb3e66e01b",
        },
    }));
    let mut refused = |id: &str, cmd: &str, args: Value| {
        cli.send(json!({"id": id, "cmd": cmd, "args": args}));
        let ack = cli.wait_for_ack(id, REPLY_BOUND);
        assert_eq!(ack["ok"], false, "{id} was accepted: {ack}");
        ack["error"].as_str().expect("an error message").to_string()
    };

    assert_eq!(
        refused(
            "stall-statistics-for-bob",
            "stall_callback",
            json!({"kind": "statistics", "contact_id": "bob"}),
        ),
        "stall kind Statistics does not take a contact_id"
    );
    assert_eq!(
        refused(
            "stall-session-for-nobody",
            "stall_callback",
            json!({"kind": "session_connecting", "contact_id": "nobody"}),
        ),
        "unknown contact_id: nobody"
    );
    assert_eq!(
        refused(
            "release-nothing",
            "release_callback",
            json!({"kind": "session_connecting"}),
        ),
        "no stall armed for SessionConnecting"
    );
    assert_eq!(
        refused(
            "crash-for-nobody",
            "crash_accept_prompt",
            json!({"contact_id": "nobody"}),
        ),
        "unknown contact_id: nobody"
    );
    assert_eq!(
        refused(
            "accept-closed",
            "accept_call",
            json!({"request_id": "7", "accept": true}),
        ),
        "accept_call prompt already closed"
    );
    assert_eq!(
        refused(
            "accept-unknown",
            "accept_call",
            json!({"request_id": "seven", "accept": true}),
        ),
        "unknown accept_call request_id: seven"
    );

    cli.command_ok(json!({
        "id": "stall-session-for-bob",
        "cmd": "stall_callback",
        "args": {"kind": "session_connecting", "contact_id": "bob"},
    }));
    cli.command_ok(json!({
        "id": "release-session",
        "cmd": "release_callback",
        "args": {"kind": "session_connecting"},
    }));
    cli.command_ok(
        json!({"id": "crash-for-bob", "cmd": "crash_accept_prompt", "args": {"contact_id": "bob"}}),
    );
    cli.command_ok(json!({"id": "crash-for-anyone", "cmd": "crash_accept_prompt", "args": {}}));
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

/// The core refuses both URLs for the same reason, so the message has to say which it means.
#[test]
fn a_server_url_that_is_refused_is_named_before_the_cli_exits() {
    let good = "https://iroh.example";
    let local = "http://127.0.0.1:1";
    let public = "http://iroh.example";
    for (relay, pkarr, named) in [(public, good, "relay URL"), (local, public, "PKARR URL")] {
        let output = Cli::command()
            .args(["--relay-url", relay, "--pkarr-relay", pkarr])
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(1));
        let event: Value = serde_json::from_slice(&output.stdout).unwrap();
        let message = event["message"].as_str().unwrap();
        assert!(
            message.starts_with(named) && message.contains("HTTPS"),
            "{event}"
        );
    }
}
