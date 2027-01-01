use crate::harness::Cli;
use serde_json::Value;
use std::process::Stdio;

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
