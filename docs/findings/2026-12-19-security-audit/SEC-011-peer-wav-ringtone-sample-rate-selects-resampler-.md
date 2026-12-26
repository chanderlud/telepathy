# SEC-011 — Peer WAV ringtone sample rate selects resampler buffers of hundreds of MiB from a 44-byte header before the accept prompt

**Final status (2026-12-22): fixed.** Channels and sample rate are checked together. Branch: `security-7-audio`. Regression test: `open_frame_source_rejects_unplayable_files` in `rust/telepathy-audio/src/player.rs`, `wav_to_sea_rejects_unsupported_channel_count` in `rust/telepathy-audio/src/player.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood high: Any saved contact triggers it with one Hello carrying 44 bytes; custom ringtones are on by default; no victim interaction; the allocation precedes the accept prompt. The only prerequisite is an output device on the victim's machine.; impact medium: Availability of the callee's client: a 44-byte peer message makes the app build resampler state that peaked at 446 MiB RSS in about 2 s and then allocate an 87.9 MiB post_buf, repeatable per call; on memory-constrained targets (Android, iOS, wasm) a single allocation of this size can abort the process. No confidentiality or integrity effect; the blast radius is the victim's process.) |
| Confidence | high: Every current trace line was verified in source. The unchanged test drove production AudioHeader::try_from and resampler_factory with the exact peer header and again observed output_frames_max = 23,040,000 while the 8 kHz control stayed at 2,880. The SEA sibling still lacks a sample-rate ceiling. The opposite very-high-rate direction remains derived from rubato source and was not executed. |
| Fingerprint | `rust-audio-player:wav-rate-resampler-buffer` |
| Review chain | reproduced by GLM 5.4 (v31) → final check by GLM 5.4 (f145) |
| Coverage units |  |

## Where the defect is

**Root cause.** AudioHeader::try_from (rust/telepathy-audio/src/player.rs:355-364) validates only channels != 0 and sample_rate != 0, unlike the call-path AudioHeader::is_valid in telepathy-core, which requires 8,000 < rate < 128,000. The ringtone processor (player.rs:1075-1091) applies no ceiling on output_frames_max() x channels before vec![0_f32; output_size]. resampler_factory (internal/utils.rs:99-107) forwards the raw rate to Fft::new_custom, whose rejection conditions are zero rate and zero chunk size, so the 4 MiB Hello ringtone cap does not bound the header-selected memory.

**Intended behaviour.** A peer ringtone that passes the 4 MiB cap must not make playback allocate processing memory scaled by header-declared values beyond what a legitimate ringtone needs: an implausible WAV sample rate should be rejected at parse time (or the resampler refused), and the resampler output scratch derived from an accepted header must stay far below the ringtone byte cap (the 8 kHz control needs 11,520 bytes).

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/session/idle.rs` (245) — An admitted peer's Hello.ringtone is checked only against the 4 MiB MAX_RINGTONE_LENGTH cap at lines 255-263 and is forwarded as other_ringtone at lines 298-300 when play_custom_ringtones is set.
- **propagation** `lib/main.dart` (136) — Dart passes the peer bytes to playSoundEffect and awaits it before acceptCallPrompt is shown at line 148, so the bytes are decoded before the callee's decision.
- **propagation** `rust/telepathy-core/src/player.rs` (72) — The Flutter wrapper hands the byte vector to AudioPlayer::play unchanged.
- **propagation** `rust/telepathy-audio/src/player.rs` (774) — AudioHeader::try_from(&bytes[0..44]) succeeds, so is_valid_wav is true and the SEA branch is skipped. input_rate = spec.sample_rate as usize at line 834 is handed to processor together with a WavFrameSource built from the bytes at lines 928-945.
- **propagation** `rust/telepathy-audio/src/player.rs` (325) — The parser reads the peer's u16 channels and u32 sample_rate at lines 355-356 and rejects only zero at lines 359-364. No plausible-range check exists.
- **propagation** `rust/telepathy-audio/src/player.rs` (1075) — Calls resampler_factory(input_rate, output_rate, channels, FRAME_SIZE / channels, FixedSync::Input) with the unmodified header rate.
- **propagation** `rust/telepathy-audio/src/internal/utils.rs` (99) — Fft::<f32>::new_custom receives the raw rates. rubato 5.1.0 derives fft_chunks = ceil(chunk_size / (fs_in / gcd)) and fft_size_out = fft_chunks x fs_out / gcd, then allocates output_f, output_buf, overlaps and output_scratch at that scale before returning.
- **propagation** `rust/telepathy-audio/src/player.rs` (1083) — output_size = output_frames_max() x channels with no ceiling. The current rerun observed 23,040,000 frames for the 1 Hz to 48 kHz header.
- **sink** `rust/telepathy-audio/src/player.rs` (1091) — vec![0_f32; output_size] allocates 92,160,000 bytes for a 44-byte header-only file before the loop's first WavFrameSource::next_frame at line 1102 returns Ok(None).

### Evidence
- `rust/telepathy-core/src/internal.rs` (82) — MAX_RINGTONE_LENGTH is 4 MiB. It bounds serialized ringtone bytes, not header-selected processing memory.
- `lib/controllers/preferences_controller.dart` (20) — Incoming custom ringtone playback defaults to enabled.
- `lib/main.dart` (148) — acceptCallPrompt is shown only after playback started at line 136, preserving pre-consent reachability.
- `rust/telepathy-audio/src/player.rs` (355) — The WAV header takes a u16 channel count and u32 sample rate. Lines 359-364 only reject zero.
- `rust/telepathy-audio/src/player.rs` (932) — The WAV branch constructs WavFrameSource and launches processor without requiring any PCM payload.
- `rust/telepathy-audio/src/internal/utils.rs` (99) — The raw rate reaches rubato 5.1.0 Fft::new_custom. Its output buffers are sized from the rate ratio during construction.
- `rust/telepathy-audio/src/player.rs` (1091) — post_buf = vec![0_f32; output_frames_max() x channels] is allocated before the first next_frame at line 1102.
- `rust/telepathy-audio/src/player.rs` (1302) — MAX_DECODED_SEA_FRAMES bounds only the SEA decode branch. The WAV branch has no equivalent bound on resampler sizing.
- `rust/telepathy-core/src/internal/messages.rs` (145) — Comparable in-repo control: the call AudioHeader::is_valid requires 8,000 < sample_rate < 128,000. The WAV ringtone header has no such range check.
- `rust/telepathy-audio/src/sea/codec/file.rs` (30) — SeaFileHeader likewise validates only sample_rate != 0, so the SEA ringtone branch shares resampler_factory's exposure.
- `rust/Cargo.lock` (3776) — The resampler is rubato 5.1.0.
- `rust/telepathy-audio/src/player.rs` (1511) — The committed regression test keeps an 8 kHz control at output_frames_max = 2880. The 44-byte 1 Hz header fails at line 1577 with 92,160,000 bytes against the 4,194,304-byte limit.

## Mechanism

A saved contact's Hello.ringtone is capped at 4 MiB and, with custom ringtones enabled by default, is played before the callee sees the accept prompt. When the bytes are a WAV, AudioHeader::try_from accepts any nonzero u32 sample rate and u16 channel count, and processor passes the rate unchanged through resampler_factory into rubato 5.1.0 Fft::new_custom with FixedSync::Input. rubato does not reject extreme ratios: it sets fft_chunks = ceil(chunk_size / (fs_in / gcd)) and fft_size_out = fft_chunks x fs_out / gcd, then allocates output_f, output_buf, overlaps and output_scratch at fft_size_out scale and plans an inverse real FFT of 2 x fft_size_out. For a 44-byte mono PCM16 header declaring 1 Hz with a 48 kHz device, fft_size_out = 23,040,000 and output_frames_max() = 23,040,000, so processor allocates post_buf of 92,160,000 bytes before its first WavFrameSource::next_frame call discovers the file has no PCM. The committed red test measured the resampler construction alone at a 446 MiB peak RSS and about 2 s wall time for 44 bytes of peer input, while an 8 kHz control needs 11,520 bytes. The same formula in the opposite direction (a very large declared rate, e.g. u32::MAX) sizes fft_size_in at fs_in / gcd, about 286 million, and FftResampler::new's filter, input and scratch buffers at that scale (multi-GB); that direction is derived from rubato source and was not executed. The SEA ringtone branch shares the exposure because SeaFileHeader also checks only sample_rate != 0.

## Reproduction (fails on current master)

- Test: `player::tests::sec_wav_ringtone_sample_rate_bounded_resampler_buffer`
- Files: `rust/telepathy-audio/src/player.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy-audio --lib --retries 0 -E 'test(sec_wav_ringtone_sample_rate_bounded_resampler_buffer)'
```

- Native interface and input: A saved contact of the victim places an incoming call whose Hello.ringtone is a 44-byte WAV header declaring a 1 Hz sample rate; the victim's app parses it and prepares ringtone playback before the accept prompt appears.

- Payload / fixture: `44-byte RIFF/WAVE header with PCM16 (audio_format 1), channels 1, sample_rate 1, byte_rate 2, block_align 2, bits_per_sample 16 and a zero-length data chunk, built with make_wav_header(1, 1, 1, 16); n`

Observed result: The test remains red at rust/telepathy-audio/src/player.rs:1577: the 44-byte peer WAV header at 1 Hz selected 92,160,000 bytes of resampler output scratch per chunk against the 4,194,304-byte limit. stderr reports output_frames_max = 23,040,000 and fft_size_out = 23,040,000 for the payload, while the 8 kHz control remains at 2,880. Nextest ran one test and reported 0 passed, 1 failed, 128 skipped. The earlier bounded reproduction measured 446 MiB peak RSS while constructing this resampler.

## Conditions

- The sender must be an admitted peer (a saved contact for a direct call); unknown endpoints are closed before their Hello is handled.
- No elevated role. A contact is already allowed to call and send a ringtone; the defect adds a header-selected memory footprint that the 4 MiB ringtone cap does not bound.
- None from the victim: the callee's app parses the header and allocates before the accept prompt is displayed.
- Custom ringtone playback is enabled (the default) and an output audio device exists so AudioPlayer::play passes device selection; the device's default rate (48 kHz here) sets the ratio.
- The ringtone needs only a valid 44-byte RIFF/WAVE PCM16 header; no PCM payload is required because the allocation precedes the first frame read.
- rubato 5.1.0 Fft::new_custom accepts any nonzero rate pair under FixedSync::Input and sizes fft_size_out as ceil(chunk / (fs_in / gcd)) x fs_out / gcd.

## Suggested fix

Bound the rate where the header is parsed and cap the derived scratch where it is allocated. Reject WAV sample rates outside the plausible audio range the call path already enforces (8,000..=128,000 Hz, matching telepathy-core AudioHeader::is_valid) in AudioHeader::try_from, adding a SampleRateOutOfRange variant to AudioFileError in rust/telepathy-audio/src/error.rs, and apply the same range to SeaFileHeader because the SEA branch shares resampler_factory. Independently, make processor refuse the resampler when output_frames_max() x channels x size_of::<f32>() exceeds a small fixed ceiling and return a ProcessingError (new ResamplerOutputTooLarge variant) instead of allocating, so a dependency change cannot reintroduce the issue.

Suggested changes:

- `rust/telepathy-audio/src/player.rs`:

```rust
// AudioHeader::try_from, after the sample_rate == 0 check (line 364)
const MIN_SAMPLE_RATE: u32 = 8_000;
const MAX_SAMPLE_RATE: u32 = 128_000;
if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&sample_rate) {
    return Err(Error::AudioFile(AudioFileError::SampleRateOutOfRange {
        sample_rate,
        min: MIN_SAMPLE_RATE,
        max: MAX_SAMPLE_RATE,
    }));
}
```

- `rust/telepathy-audio/src/player.rs`:

```rust
// processor, replacing lines 1083-1086
const MAX_RESAMPLER_SCRATCH_SAMPLES: usize = 4 * 1024 * 1024 / std::mem::size_of::<f32>();
let output_size = match resampler.as_ref() {
    Some(r) => r
        .output_frames_max()
        .checked_mul(channels_usize)
        .filter(|samples| *samples <= MAX_RESAMPLER_SCRATCH_SAMPLES)
        .ok_or(Error::Processing(ProcessingError::ResamplerOutputTooLarge {
            actual: r.output_frames_max().saturating_mul(channels_usize),
            limit: MAX_RESAMPLER_SCRATCH_SAMPLES,
        }))?,
    None => FRAME_SIZE,
};
```

- `rust/telepathy-audio/src/sea/codec/file.rs`:

```rust
// SeaFileHeader validation, alongside sample_rate == 0 (line 30)
|| self.sample_rate < 8_000
|| self.sample_rate > 128_000
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
