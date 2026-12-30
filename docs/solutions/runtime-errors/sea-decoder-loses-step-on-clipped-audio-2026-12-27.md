---
title: The SEA Decoder Lost Step With the Encoder on Clipped Audio
date: 2026-12-27
category: docs/solutions/runtime-errors/
module: telepathy-audio SEA codec
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "A loud voice or tone turns into noise for the listener"
  - "A VBR encoder with short periods panics or writes chunks the decoder refuses"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-audio/src/sea/codec/encoder/scale_factor_search.rs
  - rust/telepathy-audio/src/sea/codec/encoder/vbr/
  - rust/telepathy-audio/src/sea/codec/chunk.rs
tags: [audio, sea, codec, encoder, predictor, vbr, overflow]
---

# The SEA Decoder Lost Step With the Encoder on Clipped Audio

Findings: [MS-AUDIO-04 and MS-AUDIO-01](../../findings/2026-12-27-mutation-stress-campaign/audio.md).

## Problem

Each chunk header carries the predictor's weights as `i16`. The encoder keeps them as
`i32`, and a tone that the microphone clips drives them past that range. The header
truncated them, so the decoder began the next chunk with other weights than the
encoder. At the default 5 bits, 33 of 238 tones clipped at twice full scale drifted. The
signal-to-noise ratio of one second of such a tone fell as low as -2.8 dB.

With a VBR effort above zero, the overflow guards could also refuse every scale factor.
The search then returned the residuals of an earlier period and an empty predictor.

Widths have a similar limit. A VBR width is stored as an offset from the header's
residual size, and short periods chose widths that made the offset negative.

## Solution

`EncoderBase::begin_chunk` limits the weights before they are written, so both sides start
a chunk from the same state. Within a chunk the decoder follows the encoder in `i32`. When
the guards refuse everything, the search runs again without them. The serializer lowers
the header's residual size to fit the narrowest width.

## Prevention

A chunk header holds the encoder's last four samples of each channel, and they must equal
the last four that the decoder produced. That shows any drift through the public API.
`every_layout_stays_in_step_and_keeps_its_output` checks it for every layout and
`decoder_stays_in_step_with_the_encoder_on_clipped_tones` for clipped audio. Error bounds on
single chunks cannot find this, because the header resets the decoder at every chunk.
