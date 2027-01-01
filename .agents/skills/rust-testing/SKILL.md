---
name: rust-testing
description: Run Telepathy's Rust tests with nextest, including the core integration and stress suites. Use when testing Rust changes. For end-to-end tests over Docker Compose, use system-tests.
---

# Rust Testing

Use `cargo nextest`. If something needs `cargo test`, say why.

## Suites

Main suite:

```sh
cargo nextest run --manifest-path rust/Cargo.toml --all-targets -E 'not kind(=bench) and not binary(=core_integration_test)'
```

One package, with an optional test name:

```sh
cargo nextest run --manifest-path rust/Cargo.toml -p <package> -E 'not kind(=bench)' [<test>]
```

Core integration suite, with an optional `<module>::` or `<module>::<test>` filter:

```sh
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing [<filter>]
```

Add `--stress-count 10` to that command after changing sessions, calls, rooms, networking, teardown or related lifecycle code.

## Where tests go

[The layout rule](../../rules/code-layout.md) says which tests are integration tests and when unit tests get files of their own. Prefer an integration test. A Rust file has one `#[cfg(test)] mod tests`, as its last item: `mod tests;` with the tests in `tests.rs` or a `tests/` folder, or an inline module for a few short tests. If a test needs another condition, put a `#[cfg]` on the test. If the whole module needs one, write it as a separate attribute below `#[cfg(test)]`, because Clippy's item order lint does not recognize `#[cfg(all(test, ...))]`.

Each crate has one integration binary with modules under `tests/<binary>/`: `core_integration_test`, `audio_integration_test` and `cli_integration_test`.

- Core modules are grouped by area, so filters look like `call::` or `room::members::`. Add a test to the module for the behavior it asserts. Keep a finding ID such as `race_audit_session_` in the test name, not the file name. The finding's mechanism and fix stay in `docs/findings/`, and [the comment rules](../../rules/comments.md) say what the test itself may explain.
- `harness` holds what the core tests share: the relay, the started client, the recording frontend and the audio hosts. A fixture for one group of tests is in the `mod.rs` of its folder. The CLI tests share a process harness in `harness.rs`, and the audio tests their devices in `doubles`.
- `harness::scripted_peer` speaks the session control protocol directly, for tests that need exact control over what a peer sends or when it reads. Update its mirrored messages whenever `ProtocolMessage` or the session ALPN changes.

## Misleading results

- `EAGAIN` or `failed to spawn thread` means the run hit a task limit. That is an environment failure, not a flake. Lower `-j` when other builds or tests share the machine, and check `/sys/fs/cgroup/pids.max` and the limit of the agent's own cgroup, listed in `/proc/self/cgroup`.
- Incremental builds can hide a `queries overflow the depth limit` error that CI will hit. After changing async code, run `cargo clean -p telepathy_core` and build once with `CARGO_INCREMENTAL=0`.

## Before handing off

After a substantial change, run the main suite. For the lifecycle changes above, also run the stress suite and the system tests, using the `system-tests` skill. Report anything skipped, failing, flaky or unavailable, and why.
