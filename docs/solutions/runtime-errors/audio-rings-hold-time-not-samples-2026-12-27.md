---
title: Audio Rings Held Samples Instead of Time
date: 2026-12-27
category: docs/solutions/runtime-errors/
module: telepathy-audio rings and playout
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "A microphone with large callbacks or a 384 kHz rate sends nothing, without an error"
  - "Playback at 96 kHz and above loses samples in a burst"
  - "Each underrun clicks before its fade"
  - "Jitter raises the packet loss that a call shows"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-audio/src/processor/ring_buffer/mod.rs
  - rust/telepathy-audio/src/io/input.rs
  - rust/telepathy-audio/src/devices/cpal_host.rs
  - rust/telepathy-core/src/engine/media/connections/
tags: [audio, ring-buffer, sample-rate, underrun, jitter-buffer, packet-loss]
---

# Audio Rings Held Samples Instead of Time

Findings: [MS-AUDIO-06, MS-AUDIO-07 and MS-AUDIO-08](../../findings/2026-12-27-mutation-stress-campaign/audio.md).

## Problem

The input ring held 2,400 samples at every rate. The device callback dropped a chunk that
did not fit, and the reader waited until its whole request was there. A callback of 4,096
frames never fit. A resampler that asked for 3,840 samples waited forever.

Two smaller faults hid behind it. The playback loop took a frame before it knew that the
samples had run out, so the first frame of an underrun kept what was in the device's
buffer. The jitter buffer's caller counted a gap when its turn came and again when the
packet arrived late.

## Solution

`ring_frames` gives every ring 200 ms at the stream's rate. `RingBufferInput::read_into`
returns the samples that are there, and `RingBufferSender::write` keeps the part that
fits. Loss is counted only when a packet's turn comes.

## Prevention

Never wait for more than the other side can put into the ring. The callback size and the
device's rate belong to the driver, so
`capture_delivers_all_audio_for_every_device_rate_and_callback_size` tries both.
