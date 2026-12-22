# SEC-016 — One malformed peer audio datagram terminates the SEA output processor and drops subsequent received audio

**Final status (2026-12-22): fixed.** A malformed frame counts as lost audio. Branch: `security-7-audio`. Regression test: `output_processor_counts_malformed_sea_frame_as_loss_and_continues` in `rust/telepathy-audio/tests/audio_integration_test/processors.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood medium: An admitted peer needs an active codec-enabled call, but then one four-byte datagram deterministically triggers the defect with no race or further victim interaction.; impact medium: One malformed datagram persistently disables that peer's received-audio worker for the remainder of the call and discards later valid audio. The effect is confined to that per-peer downlink, does not crash the process, and can be recovered by rebuilding the call or output.) |
| Confidence | high: Every current production trace step and cited default was read. The real output_processor still fails on the exact malformed-frame assertion in a bounded offline run after the integration suite reorganization. The reproduction establishes processor termination and loss of the following valid frame without claiming broader process or cross-peer impact. |
| Fingerprint | `telepathy-audio/src/internal/processor.rs:output_processor:decode-frame-error-fatal` |
| Review chain | reproduced by Kimi k3.1-pro (v01) → final check by GLM 5.4 (f145) |
| Coverage units |  |

## Where the defect is

**Root cause.** rust/telepathy-audio/src/internal/processor.rs:291 uses the question-mark operator on decoder.decode_frame, making any per-frame SeaError fatal to the whole output worker. Peer datagrams have no SEA frame validation before the jitter buffer, the worker's error is only logged, and the resulting channel closure is not surfaced as a direct-call error.

**Intended behaviour.** A malformed peer audio frame must be dropped and counted, or reported as a call-level error, without silently preventing later valid frames from being decoded and played. Source, sink, and stream failures may remain fatal.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/media/connections.rs` (466) — An authenticated peer datagram of at least four bytes, other than the five-byte keepalive, reaches the audio branch. Line 479 consumes the u32 sequence and line 480 inserts all remaining bytes into the jitter buffer without checking SEA frame size or content. A four-byte datagram therefore inserts an empty payload.
- **propagation** `rust/telepathy-core/src/internal/media/connections.rs` (425) — At its playout deadline, the buffered payload is removed and sent to the output processor through sender.try_send.
- **propagation** `rust/telepathy-core/src/internal/media/audio.rs` (196) — The unbounded channel receiver is wrapped in KanalSource and passed to AudioOutputBuilder with the negotiated sample rate and codec setting.
- **propagation** `rust/telepathy-audio/src/io/output.rs` (260) — The codec-enabled path constructs a SEA decoder with a 960-byte chunk size and 480 frames per chunk. Lines 273-285 spawn output_processor and only log an error returned by it.
- **propagation** `rust/telepathy-audio/src/internal/processor.rs` (291) — decoder.decode_frame is followed by the question-mark operator, so the first InvalidFrame returns Err from output_processor. The raw-PCM branch at lines 293-296 instead warns and continues on a malformed frame size.
- **propagation** `rust/telepathy-audio/src/sea/codec/chunk.rs` (165) — Frames larger than chunk_size, shorter than four bytes, with an unknown chunk type, or with invalid scale-factor bits return SeaError::InvalidFrame. Lines 168-170 reject the empty payload used by the reproduction.
- **propagation** `rust/telepathy-audio/src/devices/cpal_host.rs` (640) — After the processor drops the ring-buffer producer, the output callback fades unavailable frames and fills the remainder with silence at lines 656-658. Processor failure does not invoke the separate CPAL stream-error callback.
- **propagation** `rust/telepathy-core/src/internal/media/connections.rs` (428) — After the processor exits and drops the receiver, a later try_send fails. audio_output logs the closed channel and breaks with Ok(()) at line 430.
- **propagation** `rust/telepathy-core/src/internal/media/call_audio.rs` (168) — The direct-call network output JoinHandle is stored by connect and is only awaited in stop, so normal call operation does not observe its early completion or restart the downlink.
- **sink** `rust/telepathy-core/src/internal/room/controller.rs` (536) — The room controller removes the completed peer connection and its shared-uplink entry. Lines 550-558 classify Ok(()) as clean, hiding the processor failure from call-level error handling.

### Evidence
- `rust/telepathy-core/src/internal/session/connect.rs` (45) — Incoming admission resolves the remote endpoint identity and rejects peers that are neither contacts nor admitted room members in the following admission checks.
- `rust/telepathy-core/src/internal/media/connections.rs` (476) — Only datagrams shorter than the four-byte header are rejected. All other non-keepalive payloads are accepted without SEA validation.
- `rust/telepathy-core/src/internal/media/connections.rs` (428) — A closed output channel is logged and converted to Ok(()) rather than an error.
- `rust/telepathy-audio/src/internal/processor.rs` (291) — The codec branch propagates decode_frame errors, while the sibling raw branch skips malformed frames.
- `rust/telepathy-audio/src/sea/codec/chunk.rs` (168) — An empty frame deterministically returns SeaError::InvalidFrame.
- `rust/telepathy-audio/src/sea/decoder.rs` (81) — Existing decoder tests establish that malformed frames return Err(SeaError::InvalidFrame), rather than being skipped.
- `rust/telepathy-audio/src/io/output.rs` (273) — The spawned worker logs an output_processor error at line 282 and exits without invoking the configured stream-error callback.
- `rust/telepathy-audio/src/devices/cpal_host.rs` (656) — Missing output samples are faded and filled with silence. This data callback does not report producer abandonment as a stream error.
- `rust/telepathy-core/src/internal/media/call_audio.rs` (168) — The direct-call output task result is inspected only while stopping the call.
- `rust/telepathy-core/src/internal/room/controller.rs` (550) — Room output completion maps Ok(()) to the clean classification.
- `rust/telepathy-core/src/internal/media/mod.rs` (49) — Codec decoding is enabled when either endpoint enables it, so both endpoints must disable it to avoid this path.
- `lib/controllers/network_settings_controller.dart` (223) — The Flutter client defaults codecEnabled to true.
- `rust/telepathy-cli/src/runner.rs` (93) — The CLI also enables the codec by default.
- `rust/telepathy-audio/tests/audio_integration_test/processors.rs` (145) — The committed regression test supplies an empty SEA frame followed by a valid encoded silent frame to the real output_processor and asserts that processing continues and writes the valid frame. The first assertion fails at line 172.

## Mechanism

An admitted contact or room member in an active call can send a four-byte audio datagram containing only a sequence header. After the receiver consumes that header, the empty payload reaches SeaDecoder and returns InvalidFrame. output_processor propagates the error and exits instead of skipping the frame, so later valid audio from that peer is not played. The direct-call output task is only joined during teardown; in a room, the resulting closed channel is treated as clean output completion and removes that peer's connection. The demonstrated effect is limited to the sending peer's received-audio path on this device and lasts until the call or output is rebuilt. No process crash, code execution, privilege gain, or effect on other peers was demonstrated. This matches the malformed-peer-media availability pattern used to calibrate comparable P2P clients, with narrow per-call impact here.

## Reproduction (fails on current master)

- Test: `processors::sec_output_processor_skips_invalid_sea_frame_and_plays_next_frame`
- Files: `rust/telepathy-audio/tests/audio_integration_test/processors.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy-audio  --retries 0 -E 'test(sec_output_processor_skips_invalid_sea_frame_and_plays_next_frame)'
```

- Native interface and input: An admitted contact or room member in an active call sends one dummy four-byte datagram containing only a big-endian sequence header. The production receiver turns this into an empty SEA payload. The local test supplies that post-header payload directly to the public output_processor, followed by one valid frame to make the persistent loss observable.

- Payload / fixture: `Empty Bytes frame, equivalent to the payload remaining after audio_output consumes a four-byte dummy sequence header`; `One valid CBR SEA frame produced locally by SeaEncoder from 480 silent i16 samples at 48,000 Hz`

Observed result: The test remains red at rust/telepathy-audio/tests/audio_integration_test/processors.rs:172: a malformed SEA frame terminated the output processor with Err(Processing(Codec(InvalidFrame))). Processing stopped on the first empty frame before the valid frame could be played. Nextest ran one test across three binaries and reported 0 passed, 1 failed, 175 skipped.

## Conditions

- The attacker must be an admitted saved contact or active-room member with an established iroh session; an unknown endpoint is closed during admission.
- A direct call or room audio connection must be active, and codec decoding must be enabled by at least one endpoint. Codec decoding is enabled by default in the Flutter client and CLI.
- The malformed datagram must pass through jitter playout. Any later valid frame from that peer is lost after the processor exits; no race is required.

## Suggested fix

Handle SeaDecoder::decode_frame errors at the per-frame boundary in output_processor: warn and count the malformed frame as loss, then continue to the next source frame, matching the raw-PCM branch. Keep source, sink, resampler, and device failures fatal as appropriate, and retain the committed regression test to prove that a valid frame after a malformed one is played.

Suggested change:

- `rust/telepathy-audio/src/internal/processor.rs`:

```rust
} else if let Some(decoder) = &mut decoder_option {
    if let Err(error) = decoder.decode_frame(&buffer, &mut decoded_buf) {
        warn!(%error, "output_frame_decode_failed");
        state.send_loss(FRAME_SIZE);
        continue;
    }
    &decoded_buf
}
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
