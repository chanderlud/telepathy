---
title: WAV Ringtones Played Their Metadata as Audio
date: 2026-12-27
category: docs/solutions/runtime-errors/
module: telepathy-audio player
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "A 32-bit float WAV becomes a ringtone of loud noise"
  - "A ringtone starts or ends with a burst of noise"
root_cause: missing_validation
resolution_type: code_fix
related_components:
  - rust/telepathy-audio/src/player/wav.rs
tags: [audio, wav, riff, ringtone, parser]
---

# WAV Ringtones Played Their Metadata as Audio

Findings: [MS-AUDIO-05 and MS-AUDIO-15](../../findings/2026-12-27-mutation-stress-campaign/audio.md).

## Problem

The reader took the format from fixed offsets and everything after byte 44 for samples.
Only the plainest WAV files are laid out like that. Float files usually have an 18-byte
`fmt ` chunk and a `fact` chunk, which puts the samples at byte 58 and misaligns all of
them. Many encoders write a `LIST` chunk with their name.

## Solution

`AudioHeader::try_from` walks the RIFF chunks. The format comes from `fmt `, the samples
from `data`, and other chunks are skipped. A `data` length of zero or past the end means the
rest of the file, because a writer that cannot seek leaves it unset. A file without either
chunk is refused. An extensible format is read from its subformat.

## Prevention

`wav_samples_are_read_from_the_data_chunk_only` stores the same samples in several layouts
and compares what is played and converted. Contacts can send a WAV as a ringtone, so the
parser also has a fuzz target in the campaign's record.
