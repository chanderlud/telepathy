---
title: The Web Build Left the Microphone Open When a Call or Its Setup Ended Early
date: 2026-12-22
category: docs/solutions/runtime-errors/
module: telepathy-core and telepathy-audio web audio
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "The browser keeps showing its recording indicator after an outgoing call is declined, unanswered or cancelled while ringing"
  - "The indicator stays on after the caller leaves while the browser still opens its microphone"
  - "The browser keeps recording after the audio worklet fails to load"
root_cause: missing_cleanup
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/call/slot.rs
  - rust/telepathy-core/src/internal/media/audio.rs
  - rust/telepathy-audio/src/platform/web_audio.rs
tags: [wasm, web-audio, microphone, call-slot, ownership, drop]
---

# The Web Build Left the Microphone Open When a Call or Its Setup Ended Early

Findings: [SEC-053](../../findings/2026-12-19-security-audit/SEC-053-accepted-incoming-call-on-the-web-build-keeps-th.md),
[SEC-054](../../findings/2026-12-19-security-audit/SEC-054-partial-web-audio-construction-lacks-determinist.md).

## Problem

Nothing owned the microphone between opening it and the call's audio taking it.

- An open input waited in a mutex shared by the whole runtime. Only a running call, room or
  audio test cleared it, so every call that ended earlier left the microphone open.
- `WebAudioWrapper::new` opens an `AudioContext` and a microphone stream, then runs several
  fallible steps. Its `Drop` did the cleanup, but it runs only for a finished wrapper. An early
  return dropped the JavaScript handles, which neither stops a track nor closes a context.

## Solution

The input lives in `CallSlot`, next to the owner it was opened for. Every way back to idle goes
through `return_to_idle`, which closes an input no audio took.

- Installing and taking compare the full slot snapshot. An input whose open finishes
  after its call ended is closed instead of reaching a newer call.
- An outgoing start installs its input in the directory turn that acquires the slot.
- The input closes after the slot lock is released, because closing calls into the browser.
- A connected call that is held for its caller to re-drive has no input, because its audio took it
  and closed it. The resumed call opens a new one in `plan_capture`. A call held before it connected
  keeps its input for the resumed call, and the input closes with the slot if nobody re-drives it.

While setup runs, `OpenMicrophone` stops its tracks on drop and `OpenAudioContext` closes its
context on drop. `ObjectUrl` does the same for the URL the worklet is loaded from. Each is wrapped as soon as
the browser returns it.

Clearing the input at each negotiation exit would miss exits and could close the microphone of a
newer call.

## Verification

The `*_releases_the_microphone` tests in `system-tests/browser` read the state of the
tracks `getUserMedia` returned. `test_failed_audio_worklet_releases_the_microphone` makes
`addModule` reject. `test_call_moved_to_a_replacement_session_sends_audio` covers the held call,
and `test_microphone_opened_too_late_for_its_call_closes` the owner check on installing.
`test_microphone_opened_too_late_for_a_held_call_closes` covers a call that was connected on a
replacement session and then lost its caller.
