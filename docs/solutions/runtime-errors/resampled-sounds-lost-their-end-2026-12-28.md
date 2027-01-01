---
title: Resampled Sounds That Lost Their End and Their Fades
date: 2026-12-28
category: docs/solutions/runtime-errors/
module: telepathy-audio sound player
problem_type: logic_error
component: service_object
severity: low
symptoms:
  - "A sound at another rate than the device stops before its end"
  - "Its fade-in is over before the sound begins"
  - "Its fades are too short or too long by the ratio of the rates"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-audio/src/player/processor.rs
tags: [audio, resampler, rubato, player, fade, ringtone]
---

# Resampled Sounds That Lost Their End and Their Fades

Finding: [MS-AUDIO-18](../../findings/2026-12-27-mutation-stress-campaign/audio.md).

## Problem

rubato's FFT resampler works on blocks. What goes in comes out half a block later, and an
incomplete last block does not come out at all. The player took the resampler's first frame
for the start of the sound, and stopped when the file had no more samples. It also measured the
fades in frames of the file and its position in frames of the device.

All shipped sounds have 44.1 kHz, so this concerned each of them on a 48 kHz device.

## Solution

The player skips as many frames as `output_delay` reports before it counts the position in the
sound. After the last samples it feeds the resampler silence until the whole sound is out, and
drops what the last block holds beyond that. The length, the position and the fades all count
frames of the device.

## Prevention

Test a player with sounds at another rate than the device, and compare every frame with its
expected level. Write the expected length into the test as a number, and include rates that are
far apart: at 44.1 and 48 kHz a mix-up of the two units changes the fades by only 9%. The older
tests of the fades used one rate, which bypasses the resampler.

Calls also resample, but their streams have no end to lose and no fades that count frames
of the sound.
