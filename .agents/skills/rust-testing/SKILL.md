---
name: rust-testing
description: "Run Telepathy's Rust test suites with nextest, including core integration and stress tests. Use when testing Rust changes; for end-to-end system tests, use system-tests."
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

`rust/telepathy-core/tests/core_integration_test/main.rs` lists the test modules. They are
grouped by area (`call`, `room`, `session`, `runtime`, `media`, `frontend`, `chat`,
`contact_removal`), so a module filter is a path such as `call::` or `room::join_races::`.
Add a test to the module for the behavior it asserts, and keep a finding ID such as
`race_audit_session_` in the test name rather than in the file name. `common` holds the
shared harness.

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

`telepathy-audio` and `telepathy-cli` follow the same layout: one integration binary each,
`audio_integration_test` and `cli_integration_test`, with modules under
`tests/<binary>/`. The CLI tests share one process harness in
`tests/cli_integration_test/harness.rs`.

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
3. Use the `system-tests` skill and run the applicable system suite, through the privileged runner if the local one cannot start.
4. Report any skipped, failing, flaky, or unavailable tests and why.
