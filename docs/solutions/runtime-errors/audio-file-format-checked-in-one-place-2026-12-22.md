---
title: Audio File Headers Chose Unbounded Playback Buffers
date: 2026-12-22
category: docs/solutions/runtime-errors/
module: telepathy-audio player
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "A 44-byte ringtone header selects a 92 MB resampler buffer"
  - "A rejected custom ringtone leaves the incoming call silent"
  - "Seven-channel WAV files lose samples and swap channels"
root_cause: missing_validation
resolution_type: code_fix
related_components:
  - rust/telepathy-audio/src/format.rs
  - rust/telepathy-audio/src/player/wav.rs
  - rust/telepathy-audio/src/sea/codec/file.rs
  - lib/core/utils/sound_effects.dart
tags: [audio, ringtone, wav, sea, resampler, validation]
---

# Audio File Headers Chose Unbounded Playback Buffers

Findings: [SEC-011](../../findings/2026-12-19-security-audit/SEC-011-peer-wav-ringtone-sample-rate-selects-resampler-.md),
[SEC-012](../../findings/2026-12-19-security-audit/SEC-012-unbounded-sea-sample-rate-drives-oversized-playb.md).

## Problem

Each consumer of a WAV or SEA header checked only for zero. Resampler buffers
grow with the channel count and with the ratio of device rate to file rate, so
limiting the rate alone leaves the same allocation reachable: 480 channels at
8,009 Hz selects as much as one channel at 1 Hz.

## Solution

`AudioFormat` checks 1 to 8 channels and 8 to 192 kHz together. Both file header
parsers build it, and `processor` reads its format from the frame source. The
player parses the whole file before it opens a stream and rejects files without a
complete audio frame. The app then rings with the default sound.

WAV chunks are rounded down to whole frames, because 480 samples do not divide
into seven channels.

## Prevention

Keep the range on file parsing. `SeaDecoder::new` also serves the audio test,
which uses the local device rate, and a 384 kHz interface must keep working.
`live_stream_round_trips_above_the_file_rate_range` covers this.
