---
title: Detached Tasks Panicked in the Web Build When They Finished
date: 2026-12-19
category: docs/solutions/runtime-errors/
module: telepathy-core runtime
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "The web app logs an uncaught 'RuntimeError: unreachable' every time it loads"
  - "Accepting an incoming call in the browser logs the same error once the microphone opens"
root_cause: wrong_api
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/runtime/mod.rs
  - rust/telepathy-core/src/internal/media/audio.rs
tags: [wasm, flutter-rust-bridge, spawn, join-handle, panic]
---

# Detached Tasks Panicked in the Web Build When They Finished

## Problem

`spawn_task` used `flutter_rust_bridge::spawn`. On native builds that is
`tokio::spawn`, where dropping the `JoinHandle` detaches the task. On the
web it is flutter_rust_bridge's `spawn_local`, which sends the task's output
to the handle and panics with "Fail to send output in spawn_local" when the
handle is gone. The wasm build aborts on panic, which in the browser is a trap:
it unwinds the current event loop turn without running destructors and
reaches the page as an uncaught `RuntimeError: unreachable`.

The core drops handles on purpose: the screenshare capability probe started
by `ScreenshareConfig::new`, the frontend event dispatcher, the statistics
forwarder, the overlay and session bootstrap tasks. The probe finishes right
after startup, so every load trapped. `ensure_web_input` (the incoming-call
microphone fix) called `flutter_rust_bridge::spawn_local` directly and dropped
its handle the same way, so every accepted incoming call trapped too.

The trap fires after the task has done its work, and wasm-bindgen-futures
clears its scheduling flag before running tasks, so the app kept working: the
cost was a leaked task, a skipped turn for tasks queued behind it, and an
uncaught error on every load that hid any real crash behind it.

## Solution

On wasm, `spawn_task` uses a small task wrapper in `runtime::web_task`: it
runs the future with flutter_rust_bridge's `SimpleAsyncRuntime`
(`wasm_bindgen_futures::spawn_local`) and sends the output to a oneshot
receiver, ignoring a closed receiver. The `JoinHandle` resolves to the same
`Result<T, Canceled>` as before, so callers did not change.
`spawn_local_task` exposes the same wrapper for futures that are not `Send`,
and `ensure_web_input` uses it.

## Verification

`system-tests/browser` loads the release web build in Chromium and fails on
any uncaught page error. Before the fix the call tests completed their steps
and then failed on the uncaught errors; with it, all three pass, including
the incoming call that opens the microphone in `ensure_web_input`.
