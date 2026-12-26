---
title: One Malformed Audio Frame Silenced the Rest of a Call
date: 2026-12-22
category: docs/solutions/runtime-errors/
module: telepathy-audio output processor
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "Call audio stops after one SEA frame that does not decode"
  - "Debug builds panic with 'attempt to add with overflow' in SeaLMS"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-audio/src/internal/processor.rs
  - rust/telepathy-audio/src/sea/codec/lms.rs
tags: [audio, sea, codec, packet-loss, overflow]
---

# One Malformed Audio Frame Silenced the Rest of a Call

Finding: [SEC-016](../../findings/2026-12-19-security-audit/SEC-016-one-malformed-peer-audio-datagram-terminates-the.md).

## Problem

The output worker returned the decoder's error, which ended the thread. Raw
frames of the wrong size were skipped without counting as loss, with a warning
for each. The SEA predictor also multiplied peer-supplied state with checked
arithmetic in debug builds.

## Solution

Both kinds of malformed frame add `FRAME_SIZE` to the loss counter and playback
continues. The first is logged, and a total follows when the source closes.
`SeaLMS` wraps, which matches release builds.

## Remaining limit

The decoder fixes its scale-factor width from the first frame that parses. If a
peer's first valid frame uses a different width from the rest, the later frames
all count as loss. Only that peer's own audio is affected.
