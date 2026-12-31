//! The `race_audit_cli_*` tests recreate findings from
//! docs/findings/2026-12-18-network-race-audit/cli-system.md.

use crate::harness::{
    COMMAND_BOUND, Cli, REPLY_BOUND, STARTUP_BOUND, ack_ok, acks, start_running_audio_test,
};
use serde_json::{Value, json};
use std::process::ExitStatus;
use std::time::Duration;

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
fn session_and_call_commands_refuse_a_contact_they_do_not_know() {
    let mut cli = Cli::spawn();
    cli.wait_for_ready();

    for command in ["start_session", "stop_session", "start_call"] {
        cli.send(json!({"id": command, "cmd": command, "args": {"contact_id": "Zoë"}}));
        let ack = cli.wait_for_ack(command, COMMAND_BOUND);
        assert_eq!(
            (ack["ok"].clone(), ack["error"].clone()),
            (json!(false), json!("unknown contact_id: Zoë")),
            "{command}"
        );
    }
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
