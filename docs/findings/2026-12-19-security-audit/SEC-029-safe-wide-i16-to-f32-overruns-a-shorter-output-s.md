# SEC-029 — Safe wide_i16_to_f32 overruns a shorter output slice on AVX2 because its loop bound ignores out.len()

**Final status (2026-12-22): fixed.** Conversions stop at the shorter slice. Branch: `security-7-audio`. Regression test: `wide_i16_to_f32_stays_inside_the_shorter_slice` in `rust/telepathy-audio/tests/audio_integration_test/processing.rs`, `wide_conversions_match_scalar_at_every_length` in `rust/telepathy-audio/src/internal/processing.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood low: Reaching the defect needs a Rust caller to pass an output shorter than the input to the doc(hidden) internal::processing module. The only production caller uses fixed equal-length 480-element buffers, so a remote peer cannot control the lengths and the deployed audio path never hits the condition. The practical risk is a future in-crate caller relying on the min-length semantics the scalar and WASM paths already provide.; impact medium: When reached, safe code performs an out-of-bounds write of 16 floats per input block into memory after the output slice (ASan: a 32-byte write 0 bytes after a 4-byte heap region), which is memory corruption from a safe API; no principal in the threat model can trigger it, and the demonstrated write landed only in adjacent memory with no further effect shown.) |
| Confidence | high: The one-line defective loop bound remains unchanged in current source. The public-API regression again fails for all seven length combinations with the expected overrun counts, and its positive control passes. The earlier AddressSanitizer report independently identified the same store at processing.rs:297. |
| Fingerprint | `rust-audio-wide-i16-to-f32-avx2-output-length` |
| Review chain | reproduced by GLM 5.4 (v21) → final check by GLM 5.4 (f145) |
| Coverage units |  |

## Where the defect is

**Root cause.** i16_to_f32_avx2 (processing.rs:272) computes `let n = ints.len();` and its `while i + 16 <= n` loop stores 16 f32 at out.as_mut_ptr().add(i) and .add(i + 8) (lines 297-298) without consulting out.len(). The safe wrapper wide_i16_to_f32 (line 114) performs no precondition check before `unsafe { i16_to_f32_avx2(ints, out, scale) }` (line 118), and its documentation states no out.len() >= ints.len() requirement. The sibling two-slice conversions f32_to_i16_simd (418), wasm_simd_i16_to_f32 (503) and wasm_simd_f32_to_i16 (573) all bound their loops by min(input.len(), output.len()), so the AVX2 i16-to-f32 path is the single inconsistent implementation.

**Intended behaviour.** A safe function must uphold memory safety for every input: it writes converted samples only within out and only while input remains, that is min(ints.len(), out.len()) elements, matching the scalar and WASM paths, and leaves memory beyond the output slice untouched.

### Trace
- **entrypoint** `rust/telepathy-audio/src/internal/processing.rs` (114) — Safe public function telepathy_audio::internal::processing::wide_i16_to_f32 takes independent ints and out slice lengths; on an AVX2 CPU it forwards both to the unsafe AVX2 routine.
- **propagation** `rust/telepathy-audio/src/internal/processing.rs` (118) — unsafe { i16_to_f32_avx2(ints, out, scale) } runs with no check that out is at least as long as ints.
- **propagation** `rust/telepathy-audio/src/internal/processing.rs` (272) — let n = ints.len(); sets the loop bound from the input length alone.
- **sink** `rust/telepathy-audio/src/internal/processing.rs` (297) — Each while i + 16 <= n iteration stores 16 f32 at out.as_mut_ptr().add(i) and .add(i + 8) (lines 297-298), writing past the end of a shorter out slice.

### Evidence
- `rust/telepathy-audio/src/lib.rs` (243) — `#[doc(hidden)] pub mod internal;` — the internal module is public, so the function is callable from any crate depending on telepathy-audio without writing unsafe code.
- `rust/telepathy-audio/src/internal/mod.rs` (18) — `pub mod processing;` completes the public path telepathy_audio::internal::processing::wide_i16_to_f32.
- `rust/telepathy-audio/src/internal/processing.rs` (112) — The wrapper's documentation only asks for a multiple-of-16 input length for performance; it states no out.len() >= ints.len() precondition.
- `rust/telepathy-audio/src/internal/processing.rs` (118) — The safe wrapper calls the unsafe AVX2 routine with no length check.
- `rust/telepathy-audio/src/internal/processing.rs` (272) — `let n = ints.len();` — the AVX2 loop bound ignores out.len().
- `rust/telepathy-audio/src/internal/processing.rs` (297) — First of two unaligned 8-float stores to out.as_mut_ptr().add(i) / .add(i + 8) with no destination-capacity guard; AddressSanitizer frame #5 for the 1-element heap output points here.
- `rust/telepathy-audio/src/internal/processing.rs` (418) — The sibling SIMD conversion f32_to_i16_simd bounds its loop with floats.len().min(output.len()).
- `rust/telepathy-audio/src/internal/processing.rs` (503) — The WASM i16-to-f32 path bounds its loop with ints.len().min(out.len()).
- `rust/telepathy-audio/src/internal/processor.rs` (270) — decoded_buf is a fixed [i16; FRAME_SIZE]; both the decoder and the raw-payload branches hand the whole 480-element array to the conversion.
- `rust/telepathy-audio/src/internal/processor.rs` (272) — pre_buf is a fixed [f32; FRAME_SIZE].
- `rust/telepathy-audio/src/internal/processor.rs` (305) — The only production call passes the two equal 480-element buffers, so a remote peer cannot create the length mismatch in the application's audio path.
- `rust/telepathy-audio/tests/sec_wide_i16_to_f32_output_length.rs` (98) — Failing assertion of the committed red test: seven length combinations each report floats written past the output slice, in counts equal to ints.len() minus out.len() rounded to whole 16-sample blocks.

## Mechanism

telepathy_audio::internal::processing::wide_i16_to_f32 is a safe public function that accepts independent input and output slice lengths. On x86_64 with AVX2 it calls i16_to_f32_avx2, whose loop is bounded only by ints.len() and which stores 16 floats per iteration with no check of out.len(), so calling it with 16 input samples and a shorter output slice writes past the end of the output allocation from safe code (AddressSanitizer: heap-buffer-overflow, 32-byte write 0 bytes after a 4-byte heap region). The only production caller, output_processor, passes fixed 480-element buffers of equal length, so a remote peer cannot control these lengths; the defect is reachable only by Rust code that calls the doc(hidden) internal module with a shorter output.

## Reproduction (fails on current master)

- Tests: `sec_wide_i16_to_f32_does_not_write_past_output_slice`, `sec_wide_i16_to_f32_converts_when_output_fits_input`
- Files: `rust/telepathy-audio/tests/sec_wide_i16_to_f32_output_length.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy-audio  --retries 0 -E 'test(sec_wide_i16_to_f32_does_not_write_past_output_slice) | test(sec_wide_i16_to_f32_converts_when_output_fits_input)'
```

- Native interface and input: A Rust integrator of telepathy-audio (or a future in-crate caller) invoking the safe public wide_i16_to_f32 with an output slice shorter than the input; no remote peer can influence the slice lengths in the current audio path.

- Payload / fixture: `wide_i16_to_f32(&[1_i16; 16], &mut vec![0_f32; 1], 1.0 / i16::MAX as f32) — 16 inputs into a one-element heap output (supplementary ASan probe, since deleted)`; `Mismatched lengths (16,0), (16,1), (16,8), (16,15), (32,16), (32,17), (480,240): constant i16 input and an out slice carved from the front of a zeroed heap buffer sized to the input length (committed `

Observed result: The security test remains red at rust/telepathy-audio/tests/sec_wide_i16_to_f32_output_length.rs:98. It reports writes past the output slice for all seven mismatched lengths: (16,0), (16,1), (16,8), (16,15), (32,16), (32,17), and (480,240). The positive control sec_wide_i16_to_f32_converts_when_output_fits_input passed, so the AVX2 path performed real conversions. Nextest ran two tests and reported 1 passed, 1 failed.

## Conditions

- x86_64 with AVX2 reported by is_x86_feature_detected!("avx2"); without AVX2 the wrapper falls back to the scalar zip, which is bounded by both lengths.
- out.len() is smaller than ints.len() rounded down to a whole 16-sample block; in the application the only caller passes 480-element buffers of equal length, so peer audio never produces the condition.
- The triggering principal is Rust code with access to the doc(hidden) telepathy_audio::internal module — an integrator or a future in-repo caller — not a remote peer.

## Suggested fix

Bound the AVX2 loop by both lengths, exactly as the scalar, WASM and f32-to-i16 SIMD paths already do, so every implementation behind the safe wrapper writes min(ints.len(), out.len()) elements. Optionally add a scalar tail so the partial block beyond the last 16 samples is converted (the AVX2 path currently converts nothing there while the scalar path converts every element) and a debug assertion in the wrapper; the committed test covers both the overrun and the full-block behaviour.

Suggested change:

- `rust/telepathy-audio/src/internal/processing.rs`:

```rust
pub unsafe fn i16_to_f32_avx2(ints: &[i16], out: &mut [f32], scale: f32) {
    let n = ints.len().min(out.len());
    let mut i = 0;
    // ... existing 16-sample loop unchanged: while i + 16 <= n { ... }
    // optional tail so short outputs still get the partial block converted:
    while i < n {
        out[i] = (ints[i] as f32 * scale).clamp(-1_f32, 1_f32);
        i += 1;
    }
}
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
