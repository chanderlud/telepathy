---
title: Device Stream Events That Ended a Call or Never Ended a Sound
date: 2026-12-27
category: docs/solutions/runtime-errors/
module: telepathy-audio device streams
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "A call ends when a headset is unplugged on iOS or the default output changes on macOS"
  - "A sound whose device is lost never ends, even when it is canceled"
root_cause: missing_validation
resolution_type: code_fix
related_components:
  - rust/telepathy-audio/src/error.rs
  - rust/telepathy-audio/src/player/playback.rs
  - rust/telepathy-core/src/internal/media/audio.rs
  - rust/telepathy-core/src/internal/media/call_audio.rs
tags: [audio, cpal, device-loss, teardown, ringtone, ios, macos]
---

# Device Stream Events That Ended a Call or Never Ended a Sound

Findings: [MS-AUDIO-02, MS-AUDIO-03 and MS-AUDIO-09](../../findings/2026-12-27-mutation-stress-campaign/audio.md).

## Problem

cpal reports two kinds of events through the error callback. After `DeviceChanged`,
`Xrun` and `RealtimeDenied` the stream goes on. After the others it may never call back
again.

A call treated `DeviceChanged` as a failure and ended. The sound player made the opposite
mistake and only logged a lost device. Its writer waited for room that no callback would
make, and a cancel waited for a fade that no callback would play.

## Solution

`is_stream_diagnostic` in `telepathy-audio` decides which events leave the stream running,
and both owners use it. A fatal event cancels the sound's writer and stands in for the end
of its fade. Calls and rooms close their streams before they deactivate the iOS audio
session, which otherwise stops the streams itself and reports a busy error.

## Prevention

Wait for a device callback only where the error callback can end the wait too. The audio
integration tests have a cpal device, `scripted_device.rs`, whose callbacks the test runs, so
a test can lose the device at any point without hardware.
