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

Each file in `rust/telepathy-core/tests/core_integration_test/` other than `common.rs` is a module.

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

## System Tests

For system-suite setup, execution, debugging, and validation, read and follow the `system-tests` skill.

Do not duplicate system-test procedures in this skill.

## Handoff

Before handing off substantial Rust work:

1. Run the main suite.
2. Run the stress suite when applicable.
3. Use the `system-tests` skill and run the applicable system suite, through the privileged runner if the local one cannot start.
4. Report any skipped, failing, flaky, or unavailable tests and why.
