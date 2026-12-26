---
title: SIMD Sample Conversions Disagreed With Their Scalar Versions on Length
date: 2026-12-22
category: docs/solutions/runtime-errors/
module: telepathy-audio processing
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "wide_i16_to_f32 writes past a shorter output slice on AVX2"
  - "Samples after the last whole SIMD block are left unconverted"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-audio/src/internal/processing.rs
tags: [audio, simd, avx2, wasm, bounds]
---

# SIMD Sample Conversions Disagreed With Their Scalar Versions on Length

Finding: [SEC-029](../../findings/2026-12-19-security-audit/SEC-029-safe-wide-i16-to-f32-overruns-a-shorter-output-s.md).

> **Updated 2026-12-26.** The vector code is gone. Every target runs one scalar version, which cost
> 0.6 µs more per 10 ms frame on x86 when it was measured.

## Problem

The AVX2 i16 to f32 loop was bounded by the input alone, so safe code could write
past the output. The vector paths of the other conversions stopped at the last
whole block. Production passes 480 samples, which hid both.

## Solution

Bound conversions by the shorter slice and finish the remainder with the scalar
function.

## Prevention

Compare each wrapper with its scalar version at lengths that leave a remainder,
such as 1, 7, 17 and 479.
