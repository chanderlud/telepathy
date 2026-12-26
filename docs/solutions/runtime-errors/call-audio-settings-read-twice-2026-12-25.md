---
title: The Other Side Heard the Wrong Pitch, or Nothing
date: 2026-12-25
category: docs/solutions/runtime-errors/
module: telepathy-core call and room audio
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "A 440 Hz tone arrives near 1,310 Hz after the microphone or noise suppression is changed while a call rings"
  - "A call stays connected and silent after an audio processor thread fails"
  - "A call from an 8, 176.4 or 192 kHz microphone is refused when noise suppression is off"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/media/audio.rs
  - rust/telepathy-core/src/internal/room/registry.rs
  - rust/telepathy-audio/src/internal/thread.rs
tags: [audio, sample-rate, capture-plan, processor, rooms]
---

# The Other Side Heard the Wrong Pitch, or Nothing

Findings: MEDIA-03, AUDIO-01, AUDIO-06 and AUDIOX-03 of the [backend design audit](../../findings/2026-12-25-backend-design-audit/README.md).

## Problem

The input device and noise suppression were read when a call was offered and again when the
microphone opened. A change in between made the frames at one rate while the peer played them
at the announced one. The system default device can change the same way without any Telepathy
setting changing.

A processor thread that failed only wrote a log line, so its call stayed connected without
sound.

The announced rate was the device's own. Peers refuse rates of 8 kHz and below and of 128 kHz
and above, so those microphones could not call anyone.

## Solution

- `CapturePlan` holds the device, the noise suppression model, the encoder effort and the
  announced header. It is made once per direct call, audio test or room. The offer and the
  opened stream both use it, and the stream resamples to the announced rate whatever rate the
  device opens at.
- A room announces its plan before it is published. A member's connection that negotiates
  earlier waits for that plan, within the time its offer allows.
- A microphone rate that peers refuse is announced as 48 kHz and resampled. The limits did not
  change, so this works with released versions.
- Each processor thread reports how it ended before it closes its channel. An error, a panic
  or a microphone that stops ends the call or room with the device message.

## Pitfalls

- Dropping an audio handle also ends its processor. The helper marks its stream as retired
  before the device closes, and a retired stream never counts as a failure.
- Joining the processor thread when a handle drops hangs, because the thread can wait on a
  channel that the same owner closes later.
- A web build aborts on a panic, so there only errors and a stopped microphone are reported.

## Tests

`media::capture_plan` measures the pitch the other side plays, and `media::processor_exit` makes
processors fail in direct calls, rooms and audio tests.
