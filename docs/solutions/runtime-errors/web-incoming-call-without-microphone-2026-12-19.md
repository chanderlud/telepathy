---
title: The Web Build Must Open the Microphone for Accepted Incoming Calls
date: 2026-12-19
category: docs/solutions/runtime-errors/
module: telepathy-core web audio
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "Accepting an incoming call in the web app panics with 'web audio wrapper was not initialized'"
root_cause: missing_workflow_step
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/media/audio.rs
tags: [wasm, web-audio, incoming-call, microphone, send]
---

# The Web Build Must Open the Microphone for Accepted Incoming Calls

## Problem

On the web build the microphone is a `WebAudioWrapper` kept in one slot.
`AudioDevices::plan_capture` reads its sample rate and `setup_input` takes it,
both with `expect`. Outgoing starts (staged and installed in the start's
directory turn), room joins and the audio test open it first. An accepted
incoming call does not: the session goes from the user's answer straight to
`setup_call`, which panicked and took down the whole web app.

Opening the microphone inside the session is not straightforward:
`WebAudioWrapper::new` awaits browser promises, so its future is not `Send`,
and sessions run on `Send` tasks.

## Solution

> **Updated 2026-12-22.** The input now lives in `CallSlot`, for the owner that opened it, and closes
> when that call ends. Room joins and the audio test open theirs in `plan_capture` too. See
> [The Web Build Left the Microphone Open](web-microphone-owned-by-the-call-slot-2026-12-22.md).

- `plan_capture` calls `ensure_web_input` first. If no input is installed it
  opens one on a local task (`spawn_local_task`) and receives
  the wrapper, which is `Send`, over a oneshot channel. An input installed by
  a start in the meantime wins; the extra one is closed.
- Both `expect` calls became `ErrorKind::AudioInputStream` errors. A failure
  to open the microphone (no device, permission refused) is a call setup error,
  which the incoming negotiation already handles: it releases the slot, emits
  `CallEnded` and sends the caller `Goodbye(AudioDeviceError)`.

## Verification

The path compiles only for `wasm32`. `cargo check -p telepathy_core --target
wasm32-unknown-unknown -Z build-std=std,panic_abort` with the atomics target
features passes, which also proves the session futures stay `Send`.
`test_native_cli_calls_browser` in `system-tests/browser` (see
[BROWSER-TESTS.md](../../BROWSER-TESTS.md)) accepts an incoming call in
headless Chromium with a fake microphone and checks that its audio reaches the
caller. It first showed that the local task here panicked once it finished: see
[web-detached-task-panics](web-detached-task-panics-2026-12-19.md).

