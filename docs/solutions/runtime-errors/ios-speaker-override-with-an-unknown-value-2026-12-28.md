---
title: The iOS Speaker Override Passed a Value That Does Not Exist
date: 2026-12-28
category: docs/solutions/runtime-errors/
module: telepathy-core iOS audio session
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "Calls on an iPhone play through the earpiece"
root_cause: wrong_api
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/media/audio.rs
tags: [audio, ios, avaudiosession, speaker, objc2]
---

# The iOS Speaker Override Passed a Value That Does Not Exist

Finding: [MS-AUDIO-12](../../findings/2026-12-27-mutation-stress-campaign/audio.md). It was
found by reading. The fix ran in the iOS Simulator, which has no earpiece, and not on an iPhone.

## Problem

The audio session called `overrideOutputAudioPort:` with 1. The constant for the speaker is the
four-character code `spkr`, so 1 meant nothing. `msg_send!` takes any integer, and the result
was thrown away, so neither the compiler nor the log showed it.

## Solution

The session sets the category option `DefaultToSpeaker` together with the category. An override
lasts only until the next route change and would also bypass connected headphones.

## Prevention

Take the values of Objective-C constants from the SDK header or from the generated `objc2`
crates, and log a call that returns `NO`.
