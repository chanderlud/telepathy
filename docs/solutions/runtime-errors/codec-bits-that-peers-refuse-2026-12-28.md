---
title: Stored Codec Bits Outside the Range Made Every Peer Refuse the Call
date: 2026-12-28
category: docs/solutions/runtime-errors/
module: telepathy-core audio controls
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "No direct call connects, while the settings show a valid number of residual bits"
root_cause: missing_validation
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/types/codec.rs
  - rust/telepathy-core/src/engine/session/messages/mod.rs
tags: [audio, codec, settings, validation, nan, handshake]
---

# Stored Codec Bits Outside the Range Made Every Peer Refuse the Call

Finding: [MS-AUDIO-17](../../findings/2026-12-27-mutation-stress-campaign/audio.md).

## Problem

A peer refuses an audio header unless it names 2 to 8 residual bits. The core clamped the
encoder effort of a new codec configuration but not its bits. The app loads the bits from its
settings unchecked and clamps only what the slider shows.

## Solution

`CodecConfig::within_limits` clamps the bits too. `f32::clamp` returns NaN for NaN, so a `max`
after it turns NaN into the lowest number of bits.

## Prevention

Check what this side sends against the rule the other side applies.
`peers_accept_the_header_whatever_bits_the_frontend_sets` asks `AudioHeader::is_valid` about the
header of a real capture plan.
