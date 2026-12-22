# SEC-012 — Unbounded SEA sample rate drives oversized playback resampler allocations

**Final status (2026-12-22): fixed.** Same change as SEC-011. Branch: `security-7-audio`. Regression test: `file_header_rejects_formats_outside_the_playback_range` in `rust/telepathy-audio/tests/audio_integration_test/sea_codec.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood medium: A saved contact can reach the path with a tiny ringtone under the default custom-ringtone setting and before call acceptance, but the attacker must already be an admitted peer and the large sizing example requires resampling to a different device rate. The path is unchanged after the session/3 protocol change.; impact medium: The source establishes attacker-controlled native FFT and buffer sizes with 23,040,000 output frames in the 1 Hz to 48 kHz case (empirically reproduced through the sibling resampler_factory test on this build), exposing the local client's memory and CPU before consent. The blast radius is the receiving application; no device crash or abort was measured.) |
| Confidence | high: Re-verified on audit worktree HEAD ee9330e6, which includes master 21d7caa0: the peer-to-player source path, missing validation, locked rubato allocation arithmetic (now also observed empirically), and pre-prompt default setting are all unchanged, and the production parser API failed the security regression test again for the intended reason. Platform-specific termination or stall behavior remains unobserved. |
| Fingerprint | `rust/telepathy-audio/src/sea/codec/file.rs:SeaFileHeader::from_frame:sample_rate-unbounded` |
| Review chain | also reported by h10-player (kimi-code/k3.1-pro) → reproduced by Kimi k3.1-pro (v07) → final check by Kimi k3.1-pro (f157) |
| Coverage units |  |

## Where the defect is

**Root cause.** SeaFileHeader::validate in rust/telepathy-audio/src/sea/codec/file.rs:23-38 checks sample_rate only for zero (line 30). rust/telepathy-audio/src/player.rs:798 copies the unbounded value into spec.sample_rate, line 834 turns it into input_rate, and lines 1075-1091 pass it to resampler_factory and size post_buf from output_frames_max()*channels; rust/telepathy-audio/src/internal/utils.rs:86-110 applies no input/output ratio bound before rubato sizes its FFT and buffers. The SEA parser and resampler_factory files are byte-identical to audit base 4b98197d. player.rs contains later fade changes and the sibling WAV regression test, but its cited sample-rate propagation and allocation code is unchanged from re-verification HEAD 6a73c2a4 to current HEAD ee9330e6.

**Intended behaviour.** Every SEA file header accepted from untrusted bytes must have a sample rate in a small supported range, and playback must reject rates whose input/output ratio would make resampler FFT or output buffers exceed a fixed bound before allocation.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/session/idle.rs` (245) — An admitted contact's Hello { ringtone, audio_header, room_hash, offer_id } is matched here. The live audio_header is validated with is_valid (bounded sample rate) at line 250 and the ringtone only with ringtone_is_within_limit (4 MiB) at line 255; with custom ringtones enabled the bytes become other_ringtone at line 299 and are passed to negotiate_incoming_call at line 345 with no SEA sample-rate validation.
- **propagation** `rust/telepathy-core/src/flutter/callbacks.rs` (46) — The optional ringtone byte vector is passed unchanged to the Dart accept_call callback at line 52 (invoke(&accept_call, (contact_id, ringtone, dart_cancel))).
- **propagation** `lib/main.dart` (133) — Dart selects the peer-provided bytes (bytes = ringtone, line 133) and awaits playSoundEffect at line 136 before acceptCallPrompt at line 148.
- **propagation** `lib/core/utils/sound_effects.dart` (19) — The bytes cross into SoundPlayer.play; the surrounding DartError handler handles returned errors, not a native allocator abort.
- **propagation** `rust/telepathy-audio/src/player.rs` (793) — When the bytes are not a valid WAV, the SEA fallback (lines 790-823) parses the first 14 bytes with SeaFileHeader::from_frame, copies header.sample_rate to spec.sample_rate at line 798, and applies the separate 6,000-frame decode cap at line 803; the only later check is spec.sample_rate == 0 at line 829.
- **propagation** `rust/telepathy-audio/src/sea/codec/file.rs` (23) — Validation (lines 23-38) rejects sample_rate == 0 at line 30 but accepts 1, 7, u32::MAX, and every other nonzero u32; from_frame (lines 40-65) parses sample_rate from bytes 10..14 at line 53 and returns Ok. This file is byte-identical to the audit base 4b98197d.
- **propagation** `rust/telepathy-audio/src/player.rs` (834) — spec.sample_rate becomes input_rate at line 834 and reaches processor at line 943, which calls resampler_factory(input_rate, output_rate, channels_usize, FRAME_SIZE / channels_usize, FixedSync::Input) at lines 1075-1081; the ratio computed at line 1065 only sizes the fade and bounds nothing.
- **propagation** `rust/telepathy-audio/src/internal/utils.rs` (99) — For differing rates and nonzero channels, Fft::new_custom receives the unbounded input rate without any ratio or allocation-size check; unchanged since the audit base.
- **sink** `rust/telepathy-audio/src/player.rs` (1091) — Rubato allocates FFT state from the computed fft_size_out, and processor computes output_size = output_frames_max()*channels at lines 1083-1086 and allocates post_buf of that many f32 at line 1091; for input 1 Hz, output 48,000 Hz, one channel, and 480-frame chunks the sibling WAV test on this build observed output_frames_max = 23,040,000, i.e. 92,160,000 bytes in post_buf alone.

### Evidence
- `rust/telepathy-audio/src/sea/codec/file.rs` (30) — The only sample_rate rejection in SeaFileHeader::validate is equality with zero; unchanged since the audit base.
- `rust/telepathy-audio/src/player.rs` (798) — The SEA header's sample_rate is copied directly into the playback spec (was line 791 at the audit base; shifted by the fade_gain helper added above).
- `rust/telepathy-audio/src/internal/utils.rs` (99) — resampler_factory calls rubato Fft::new_custom without a ratio bound; file unchanged since the audit base.
- `rust/Cargo.lock` (3776) — The locked dependency is still rubato 5.1.0 (version at line 3777; the lock gained only iroh-relay and serde_json dependency lines far below). Its locally available src/synchro.rs:298-329 computes fft_chunks=ceil(480/(S/gcd(S,O))) and fft_size_out=fft_chunks*O/gcd, then allocates output_f, output_buf, an inverse real-FFT plan, and per-channel overlaps; lines 474-488 make output_frames_max equal fft_size_out for this FixedSync::Input case. S=1 and O=48,000 yield 23,040,000, which the sibling WAV test printed on this build.
- `rust/telepathy-audio/src/player.rs` (1083) — output_size is output_frames_max()*channels (lines 1083-1086) and becomes the post_buf allocation length at line 1091 (was lines 1079 and 1087 at the audit base).
- `rust/telepathy-audio/src/player.rs` (1511) — The audit's sibling WAV regression test sec_wav_ringtone_sample_rate_bounded_resampler_buffer is also red on this build: resampler accepted 1 Hz -> 48,000 Hz with output_frames_max = 23040000, fft_size_in = 480, fft_size_out = 23040000, and a 44-byte header selected 92,160,000 bytes of output scratch against the 4 MiB cap. This demonstrates the sink arithmetic of this record on the current code and that the remediation's resampler_factory ceiling is also absent.
- `rust/telepathy-core/src/internal/messages.rs` (144) — The comparable live AudioHeader::is_valid (lines 144-147) requires sample_rate > 8,000 and < 128,000; the SEA file-header path lacks this control (was line 103 at the audit base).
- `rust/telepathy-core/src/internal/session/idle.rs` (431) — ringtone_is_within_limit enforces only MAX_RINGTONE_LENGTH, defined as 4 MiB in rust/telepathy-core/src/internal.rs:82 (was lines 377 and 69 at the audit base).
- `lib/main.dart` (133) — Custom ringtone playback (playSoundEffect at line 136) occurs before the accept-call prompt at line 148 (was line 145).
- `lib/controllers/preferences_controller.dart` (20) — playCustomRingtones defaults to true; unchanged.
- `rust/telepathy-audio/tests/audio_integration_test/sea_codec.rs` (331) — The committed security regression test sec_sea_file_header_rejects_unbounded_sample_rates, moved byte-for-byte from rust/telepathy-audio/tests/sea_codec_test.rs by commit 20ebd637 (integration tests reorganized, PR #144), asserts SeaError::InvalidFile for unbounded sample rates at line 342 and fails because from_frame returns Ok for sample_rate=1.

## Mechanism

Re-verified on audit worktree HEAD ee9330e6, which includes master 21d7caa0: still present, unchanged in shape. An admitted saved contact can supply a custom Hello ringtone that is played before the local accept-call prompt. The Hello arm now carries offer_id (telepathy/session/3, PR #140) and rejects an invalid live audio_header, but the ringtone bytes are still checked only against the 4 MiB cap and reach the Dart accept_call callback when custom ringtones are enabled (the default). The SEA geometry checks do not bound sample_rate: SeaFileHeader::validate (rust/telepathy-audio/src/sea/codec/file.rs:23-38) rejects only zero, and the player copies any other u32 into rubato Fft resampler construction; the only later check is spec.sample_rate == 0 (player.rs:829). With sample_rate=1, a 48,000 Hz output, one channel, and the player's 480-frame input chunk, locked rubato 5.1.0 computes fft_size_out=23,040,000 and allocates multiple buffers and an inverse FFT plan from that value; the player then allocates another 23,040,000-f32 post_buf (player.rs:1091). On this build the audit's sibling WAV regression test (player.rs:1511) empirically printed output_frames_max = 23040000 for 1 Hz -> 48,000 Hz and 92,160,000 bytes of output scratch, confirming the arithmetic on the current dependency set. The committed parser test, moved unchanged into rust/telepathy-audio/tests/audio_integration_test/sea_codec.rs, still fails because from_frame returns Ok for sample_rate=1. No device playback, RSS measurement, or application abort was attempted, so those stronger effects remain source-derived risks rather than observed results.

## Reproduction (fails on current master)

- Test: `sea_codec::sec_sea_file_header_rejects_unbounded_sample_rates`
- Files: `rust/telepathy-audio/tests/audio_integration_test/sea_codec.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy-audio  --retries 0 -E 'test(sec_sea_file_header_rejects_unbounded_sample_rates)'
```

- Native interface and input: A dummy admitted contact supplies a tiny SEA ringtone header whose sample_rate is 1 instead of a supported audio rate; the local victim has custom ringtones enabled and a 48,000 Hz output device for the source-derived sizing example.

- Payload / fixture: `14-byte header: bytes 0..4=ASCII seac, version=1, channels=1, chunk_size=960 as little-endian u16, frames_per_chunk=480 as little-endian u16, and sample_rate in {1, 7, u32::MAX} as little-endian u32.`

Observed result: The parser rerun ran 1 test: 0 passed, 1 failed, 44 skipped. The assertion at tests/audio_integration_test/sea_codec.rs:342 failed because from_frame returned Ok(SeaFileHeader { version: 1, channels: 1, chunk_size: 960, frames_per_chunk: 480, sample_rate: 1 }). The sibling WAV rerun also ran 1 test: 0 passed, 1 failed, 128 skipped. It printed output_frames_max = 23040000, fft_size_in = 480, and fft_size_out = 23040000 for 1 Hz to 48,000 Hz, then failed because a 44-byte peer WAV header selected 92160000 bytes of resampler output scratch against the 4194304-byte limit.

## Conditions

- The attacker is an admitted saved contact able to send Hello.ringtone.
- Custom ringtones are enabled, which is the default, and the output device rate differs from the malicious input rate so resampling is constructed.
- No call acceptance is required before ringtone parsing and playback initialization; normal incoming-call delivery is required.
- The full playback path requires an otherwise valid SEA header and at least one valid chunk; the committed minimal parser reproduction uses only the 14-byte header.
- The allocation calculation is the locked rubato 5.1.0 FixedSync::Input implementation.

## Suggested fix

Reject unsupported SEA sample rates in SeaFileHeader::validate before decoding or playback, using the live AudioHeader range (rust/telepathy-core/src/internal/messages.rs:144-147) as the repository's existing baseline. Also enforce a fixed resampling-ratio or output-size ceiling in resampler_factory so the sibling WAV parser (whose audit test at player.rs:1511 is also red) cannot reach the same allocation pattern.

Suggested change:

- `rust/telepathy-audio/src/sea/codec/file.rs`:

```rust
if self.sample_rate <= 8_000 || self.sample_rate >= 128_000 {
    return Err(SeaError::InvalidFile);
}
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
