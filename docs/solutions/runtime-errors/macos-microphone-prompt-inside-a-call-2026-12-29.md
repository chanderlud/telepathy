---
title: First Call on a Mac Waited for the Microphone Prompt
date: 2026-12-29
category: docs/solutions/runtime-errors/
module: Flutter call start
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "The first call on a Mac shows Connecting although the other side has accepted"
  - "A hang-up during the microphone prompt reaches nobody until the prompt is answered"
  - "After a refusal, calls run and the other side hears silence"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - lib/core/calls/microphone_permission.dart
  - macos/Runner/MainFlutterWindow.swift
tags: [macos, microphone, permission, coreaudio, cpal, hang-up]
---

# First Call on a Mac Waited for the Microphone Prompt

Findings: [MS-FLUTTER-75](../../findings/2026-12-27-mutation-stress-campaign/flutter.md) and
[MS-AUDIO-20](../../findings/2026-12-27-mutation-stress-campaign/audio.md).

## Problem

macOS asks for the microphone when a program opens it, and holds that call until the user
answers. The app opened it after the other side had accepted. The task that runs the call sat
in CoreAudio, so it could not hear a hang-up. If the user refuses, CoreAudio opens the
microphone anyway and delivers silence, so the app never noticed.

## Solution

The app asks through `AVCaptureDevice.requestAccess` before it starts, accepts or joins anything,
as it already did on phones. `permission_handler` has no macOS version, so
`MainFlutterWindow` answers a method channel. A refusal ends the attempt with the message that
phones show.

## Prevention

Settle every system prompt before another person is involved. The tests of the prompt run for
each platform in `askingPlatforms`, so a platform that asks has to be added there.
