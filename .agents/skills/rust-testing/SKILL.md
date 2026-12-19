---
name: rust-testing
description: "Use this skill when testing Rust changes in Telepathy. Covers nextest commands, core integration tests, focused tests, stress testing, and handoff requirements. For end-to-end system testing, use the system-tests skill."
---

# Rust Testing

Prefer `cargo nextest`. Use `cargo test` only when required, and state why.

## Main Suite

```sh
cargo nextest run --manifest-path rust/Cargo.toml --all-targets -E 'not kind(=bench) and not binary(=core_integration_test)'
```

## Core Integration Suite

```sh
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing
```

Focused module:

```sh
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing <module>::
```

Focused test:

```sh
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing <module>::<test>
```

Integration modules:

* `audio_streams`
* `call_end_copy`
* `call_lifecycle`
* `contact_removal`
* `device_failures`
* `frontend_events`
* `identity_switch`
* `offer_protocol`
* `peer_crypto`
* `race_audit_call_video`
* `race_audit_call_video_2`
* `race_audit_directory`
* `race_audit_facade`
* `race_audit_room_media`
* `race_audit_runtime`
* `race_audit_session`
* `race_call_negotiation`
* `race_manager_dials`
* `race_protocol_transport`
* `race_room_controller`
* `race_session_collision`
* `race_state_lifecycle`
* `race_video_transport`
* `room_lifecycle`
* `runtime_readiness`
* `session_lifecycle`
* `video_sessions`

`scripted_peer` is a helper module, not a test module: a peer that speaks the session
control protocol directly, for tests that need exact control over what a peer sends
or when it reads. Update its mirrored messages whenever `ProtocolMessage` or the
session ALPN changes.

## Package Tests

Package suite:

```sh
cargo nextest run --manifest-path rust/Cargo.toml -p <package> -E 'not kind(=bench)'
```

Focused test:

```sh
cargo nextest run --manifest-path rust/Cargo.toml -p <package> <test>
```

## Stress Tests

For session, call, room, network, teardown, or related lifecycle changes:

```sh
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing --stress-count 10
```

Tasks (processes and threads) are capped in Coder workspaces: 8,192 for the
container, and less for the systemd service an agent runs in unless that service sets
`TasksMax=infinity` (check `systemctl show <service> -p TasksMax` for the unit in
`/proc/self/cgroup`). A run that hits a cap fails tests with `EAGAIN` on thread
spawn, which looks like a flake. Treat a failure that logs `failed to spawn thread`
as an environment failure, and lower `-j` when other builds or test runs share the
workspace.

Before trusting a green incremental build after a change to async code, check a clean
one (`cargo clean -p telepathy_core`, then `CARGO_INCREMENTAL=0`): incremental builds
can hide a `queries overflow the depth limit` error that CI will hit.

## System Tests

For system-suite setup, execution, debugging, and validation, read and follow the `system-tests` skill.

Do not duplicate system-test procedures in this skill.

## Handoff

Before handing off substantial Rust work:

1. Run the main suite.
2. Run the stress suite when applicable.
3. Use the `system-tests` skill and run the applicable system suite.
4. Report any skipped, failing, flaky, or unavailable tests and why.
