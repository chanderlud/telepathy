---
title: One Dart Exception Stopped Every Later Event
date: 2026-12-22
category: docs/solutions/runtime-errors/
module: telepathy-core Flutter callbacks
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "Dart throws exception but Rust side assume it is not failable"
  - "The app shows no further call states, session states or messages until it restarts"
root_cause: missing_validation
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/flutter/mod.rs
  - rust/telepathy-core/src/engine/frontend_events/mod.rs
tags: [flutter-rust-bridge, callbacks, panic, dispatcher, web]
---

# One Dart Exception Stopped Every Later Event

Finding: [SEC-048](../../findings/2026-12-19-security-audit/SEC-048-a-dart-callback-exception-permanently-disables-t.md).

## Problem

One task delivers all events to Dart. The bridge turns an exception from a callback declared
as `DartFnFuture<()>` into a Rust panic, which ended that task. On the web a panic ends the
whole core.

## Solution

The one event handler is declared as `DartFnFuture<anyhow::Result<()>>`. The generated code
then returns the exception as an error, and the dispatcher logs it and goes on. Nothing panics,
so no unwind guard is needed and the web build is covered by the same code.

## Prevention

- Keep the event handler's `Result`: a handler declared without it would make the bridge panic.
- An accept prompt is an `IncomingCall` event, and a failed handler declines the call. The web
  is the only build where a plain `bool` ended the core, so
  `test_a_call_whose_prompt_fails_to_open_is_declined` in `system-tests/browser` covers it.
