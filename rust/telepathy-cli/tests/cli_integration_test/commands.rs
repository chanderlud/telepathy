//! The command loop answers every command by its request id and keeps
//! answering while a long-running command, such as the audio test, is in
//! progress.
//!
//! The `race_audit_cli_*` tests recreate findings from
//! docs/findings/2026-12-18-network-race-audit/cli-system.md, and
//! `race_audit_cli_2_*` from cli-system-2.md.

use crate::harness::{COMMAND_BOUND, Cli, STARTUP_BOUND, ack_ok, acks};
use serde_json::json;
use std::process::ExitStatus;
use std::time::Duration;

/// A malformed command is rejected locally, so a correct CLI answers at once.
const REPLY_BOUND: Duration = Duration::from_secs(5);

/// Starts the audio test and returns once its loopback is observably running.
pub(crate) fn start_running_audio_test(cli: &mut Cli) {
    cli.send(json!({"id": "audio-1", "cmd": "audio_test"}));
    cli.wait_for_unless_rejected(
        "statistics from the running audio test",
        STARTUP_BOUND,
        Some("audio-1"),
        |value| value["type"] == "statistics",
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

/// Finding `facade-2` at the CLI surface: `restart_manager` before the
/// manager was ever started waits for a revision nobody applies, with none of
/// the bounds the other runtime-dependent commands carry. Every later command,
/// including `shutdown`, stays queued behind it.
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

/// The core knows a contact by its peer ID, so removing one of two contacts with the same
/// peer would also cut the other one off.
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
