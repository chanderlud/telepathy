---
title: Box the Call Inside the Session Future to Stay Within rustc's Query Depth
date: 2026-12-19
category: docs/solutions/workflow-issues/
module: telepathy-core build
problem_type: build_error
component: tooling
severity: high
symptoms:
  - "error: queries overflow the depth limit! (query depth increased by 130 when computing layout of an async block)"
  - "The build passes incrementally but fails after cargo clean, or fails after an unrelated small change"
root_cause: type_complexity
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/session/negotiation/mod.rs
tags: [rustc, recursion-limit, async, future-layout, ci]
---

# Box the Call Inside the Session Future to Stay Within rustc's Query Depth

## Problem

After the network race audit fixes merged, a clean build of the core's own tests,
the integration tests and the CLI failed with `queries overflow the depth
limit!` while computing the layout of futures that embed a session
(`initialize_session`, `Iteration::spawn_direct`). The session's future
contained the whole negotiation, call controller, media and video futures, and
its layout query chain sat at about 130 against rustc's default limit of 128.
Incremental builds reused cached query results and hid it, and a one-line change
elsewhere could tip a crate over.

## Solution

`perform_call_handshake_dispatch` boxes both `call_handshake` and
`room_handshake`. The session future then holds a pointer to the call instead
of its whole state machine, which costs one allocation per call. No crate needs
a raised `recursion_limit`.

## Verification

`cargo clean -p telepathy_core -p telepathy-cli`, then
`CARGO_INCREMENTAL=0 cargo build -p telepathy_core --features integration-testing --lib --tests -p telepathy-cli --all-targets`
passes, as does the wasm check.

## Prevention

When this error appears, check a clean, non-incremental build before trusting a
green incremental one, and box at the boundary where one long-lived future
embeds another subsystem's future, instead of raising `recursion_limit` in
each consumer.

