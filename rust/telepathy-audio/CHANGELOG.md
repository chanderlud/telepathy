# Changelog

## Unreleased

- Live inputs and tagged outputs can change noise suppression and SEA settings while running.
- The hidden `processor` module now exposes `process_input` with `InputEffects` and
  `process_output` with `DecodeFrames` in place of `input_processor` and `output_processor`.
  The stream builders still support fixed-format audio.

## 0.3.0

The first release on crates.io. Versions before it were only used inside Telepathy.
