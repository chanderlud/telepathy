---
title: iOS Aborted the App When a Sound Started While the Audio Session Changed
date: 2026-12-29
category: docs/solutions/runtime-errors/
module: telepathy-audio player
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "The app stays at Connecting after the other side has accepted and is gone nine seconds later"
  - "Start: RPC timeout. Apparently deadlocked. Aborting now."
root_cause: thread_violation
resolution_type: code_fix
related_components:
  - rust/telepathy-audio/src/devices/mod.rs
  - rust/telepathy-core/src/internal/media/audio.rs
tags: [audio, ios, avaudiosession, coreaudio, deadlock, player, simulator]
---

# iOS Aborted the App When a Sound Started While the Audio Session Changed

Finding: [MS-AUDIO-21](../../findings/2026-12-27-mutation-stress-campaign/audio.md). It was seen in
the iOS Simulator. No iPhone was used.

## Problem

A call activates the audio session with a microphone, and iOS then replaces the output device. The
outgoing sound can start in the same milliseconds. Its stream starts on the old device, and neither
the start nor the activation returns. Core Audio aborts the process after nine seconds. No crash report
was found, only the line in the system log.

## Solution

The player starts its stream, and the call changes the session, under
`telepathy_audio::devices::lock_session_change`. It exists only on iOS.

## Prevention

- Code that opens a stream outside a call, or changes the session, has to hold the lock on iOS.
- To look for this kind of overlap, start the app afresh for each run and move the delay between the
  two steps in small amounts. Calls with an instant answer met it once in 13.
