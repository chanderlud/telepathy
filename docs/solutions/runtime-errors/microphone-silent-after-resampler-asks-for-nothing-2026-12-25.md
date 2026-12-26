---
title: A 22.05 kHz Microphone Went Silent After 30 Milliseconds
date: 2026-12-25
category: docs/solutions/runtime-errors/
module: telepathy-audio input processor
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "The other side hears nothing although the call is connected"
  - "Only microphones at 11.025 or 22.05 kHz are affected, with noise suppression on"
  - "The input processor thread ends or panics without an error in the call"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-audio/src/internal/processor.rs
tags: [audio, resampler, end-of-stream, mute, nan, denoiser]
---

# A 22.05 kHz Microphone Went Silent After 30 Milliseconds

Findings: AUDIOX-01 and AUDIOX-02 of the [backend design audit](../../findings/2026-12-25-backend-design-audit/README.md).

## Problem

With a fixed output size the resampler sometimes holds enough samples for the next frame and
asks for none. The input processor passed that request on as an empty read, got 0 samples back
and took it for the end of the stream. Rates whose blocks divide evenly into 10 ms frames never
ask for nothing, so 44.1 and 48 kHz microphones were not affected.

A single NaN sample from a device also ended the thread. The resampler and the noise
suppressor both panic when their FFT produces a NaN.

## Solution

- Only a read that asked for samples can report the end of the stream.
- While muted, each pass resets the resampler. The next request then asks for input, so the
  processor keeps reading and still notices the end of the stream. It also discards what was
  captured before the unmute.
- Captured samples are bounded before the resampler and the noise suppressor. NaN becomes
  silence, and the rest is limited to 16 times full scale.

## Pitfall

Skipping the empty read is not enough. A muted processor never gives the resampler a frame to
process, so it would ask for nothing forever and spin at full speed.

## Remaining limit

A processor thread that fails for another reason still only writes a log line, and the call
stays connected and silent. Recommendation 4 of the audit covers that.
