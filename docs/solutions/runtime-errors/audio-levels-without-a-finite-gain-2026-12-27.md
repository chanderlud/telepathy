---
title: An Audio Level That Is Not Finite Outlived the Next Valid One
date: 2026-12-27
category: docs/solutions/runtime-errors/
module: telepathy-core audio controls
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "Every sample is full-scale noise after an infinite volume"
  - "Contacts stay silent after the volume is set back to a valid level"
root_cause: missing_validation
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/media/controls.rs
  - rust/telepathy-audio/src/internal/utils.rs
  - rust/telepathy-audio/src/player/mod.rs
tags: [audio, volume, decibel, nan, infinity, validation]
---

# An Audio Level That Is Not Finite Outlived the Next Valid One

Finding: [MS-AUDIO-16](../../findings/2026-12-27-mutation-stress-campaign/audio.md).

## Problem

The output volume was applied to open streams as a difference from the level before.
Infinity minus infinity is NaN, so one infinite or NaN level left each stream at NaN after
the next valid one. A very low level also swallowed the contact's own volume.

## Solution

`finite_gain` refuses a level when it or its gain is not finite. The setters log it and keep
the last level. They return no error, because the app applies its stored levels while it
starts. Each stream keeps the contact's own volume and computes its gain from that and the
output volume.

## Prevention

Compute shared state from its sources instead of adding differences to it.
`a_level_without_a_finite_gain_is_refused_and_leaves_no_trace` sets a broken level and then a
valid one.
