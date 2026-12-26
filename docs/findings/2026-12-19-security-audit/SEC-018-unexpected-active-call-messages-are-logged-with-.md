# SEC-018 — Unexpected active-call messages are logged with full peer payloads

**Final status (2026-12-22): fixed.** Protocol messages print payload sizes. Branch: `security-3-content`. Regression test: `an_unexpected_call_message_is_logged_without_its_payload` in `rust/telepathy-core/src/internal/call/controller/tests.rs`, `debug_output_describes_payloads_without_copying_them` in `rust/telepathy-core/src/internal/messages.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood medium: A saved contact needs an active direct call, but can then trigger the path with one ordinary protocol frame and repeat it without further victim interaction; error logging is enabled by the release default.; impact medium: The demonstrated fourfold single-event expansion is repeatable for the call lifetime and feeds uncapped client-side logs, creating peer-paced memory and disk consumption. The test did not measure a full-disk outage or queue saturation.) |
| Confidence | high: Current source still has the full Debug formatting sink and untruncated logging layers. The unchanged test exercised the real active-call controller at the current revision and failed specifically on the missing log-size bound with the same measured rendered length. |
| Fingerprint | `telepathy-core/src/internal/call/controller/mod.rs:unexpected-message-debug-log-unbounded` |
| Review chain | reproduced by Kimi k3.1-pro (v12) → final check by GLM 5.4 (f145) |
| Coverage units |  |

## Where the defect is

**Root cause.** The call controller's catch-all arm at rust/telepathy-core/src/internal/call/controller/mod.rs:420 uses ?message on the complete peer-controlled ProtocolMessage. ProtocolMessage derives Debug and contains variable-length Vec payloads, so formatting expands every payload byte into text without an output bound. The controller has no separate log-size control, and the logging layers preserve the full field.

**Intended behaviour.** Unexpected-message telemetry should contain only fixed-size metadata, such as the protocol variant, and its rendered size should be independent of peer payload length. Payload bytes should not be copied into application logs.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/call/controller/mod.rs` (381) — The active direct-call controller reads the next peer frame from the session control stream.
- **propagation** `rust/telepathy-core/src/internal/session/mod.rs` (529) — The frame is decoded into a ProtocolMessage, including variable-length fields such as Hello.ringtone, before the controller handles it.
- **propagation** `rust/telepathy-core/src/internal/call/controller/mod.rs` (420) — Variants other than Goodbye, Chat, Video, and a matching Withdraw reach an error event whose ?message field Debug-formats the complete decoded value.
- **propagation** `rust/telepathy-core/src/flutter/logging.rs` (23) — The native release default telepathy_core=warn enables this error event. The compact Dart layer and JSON trace_file_layer do not truncate its message field.
- **sink** `rust/telepathy-core/src/flutter/logging.rs` (189) — The full JSON event is handed to the non-blocking RollingFileAppender. Its daily rotation supplies no per-file size or retention bound, so repeated peer events cause continuing disk growth.

### Evidence
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (420) — The catch-all logs the complete message with ?message at error level.
- `rust/telepathy-core/src/internal/messages.rs` (62) — Hello.ringtone is an Option<Vec<u8>>, and ProtocolMessage derives Debug at line 59, producing a decimal byte list for the vector.
- `rust/telepathy-core/src/internal/session/bootstrap.rs` (500) — The receive codec enforces SESSION_MAX_FRAME_LENGTH per frame. This does not impose a rendered-log limit.
- `rust/telepathy-core/src/flutter/logging.rs` (56) — The trace appender rotates daily and configures no maximum file size or retained-file count.
- `rust/telepathy-core/src/flutter/logging.rs` (108) — The compact native layer copies the complete formatted line to the Dart log stream when that stream is installed.
- `rust/telepathy-core/src/internal/call/controller/tests.rs` (441) — The committed regression test requires every captured call_controller_unexpected_message line to remain below 4 KiB. The assertion fails with a 4,194,585-byte line.

## Mechanism

During an active direct call, an admitted contact can send an unexpected ProtocolMessage such as Hello with a large ringtone. The controller logs the entire decoded value with Debug formatting at error level. A bounded local reproduction sent one 1 MiB dummy ringtone and captured a 4,194,585-byte log line. The 8 MiB frame limit bounds only each input frame, not the formatted event or the number of repetitions. Native release logging enables error events by default, sends the full compact event to the Dart log stream, and writes the full JSON event to a daily-rotated file without a size or retention limit, allowing peer-paced client log and disk growth for the duration of the call.

## Reproduction (fails on current master)

- Test: `internal::call::controller::tests::sec_unexpected_call_message_is_logged_without_the_full_payload`
- Files: `rust/telepathy-core/src/internal/call/controller/tests.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy_core --lib --features native --retries 0 -E 'test(sec_unexpected_call_message_is_logged_without_the_full_payload)'
```

- Native interface and input: A dummy saved contact in an active direct call writes one unexpected Hello frame to the real session control stream; no deployed endpoint or external identity is involved.

- Payload / fixture: `ProtocolMessage::Hello { ringtone: Some(vec![0x5A; 1_048_576]), audio_header: AudioHeader { sample_rate: 48_000, codec_enabled: false, vbr: false, residual_bits: 5.0 }, room_hash: None, offer_id: 1 }`

Observed result: The test remains red at rust/telepathy-core/src/internal/call/controller/tests.rs:441: a call-controller log line must stay bounded, but one was 4,194,585 bytes. Nextest ran one test and reported 0 passed, 1 failed, 231 skipped. One 1 MiB peer payload still produces the same 4,194,585-byte log line on the real call-controller path.

## Conditions

- The attacker is a saved contact admitted to a Telepathy session and participating in an active direct call with the victim.
- A direct call must already be active; the victim normally accepts an incoming call or initiates an outgoing call before messages reach this controller.
- The peer sends an unexpected protocol variant with a large Vec payload that fits the 8 MiB frame limit, and can repeat it while the call remains active.
- File growth applies on native non-Android builds when the working directory is writable. The default release filter enables error events unless an environment filter overrides it.

## Suggested fix

Keep the unexpected-message event but replace full Debug formatting with a fixed-size variant identifier. Do not include ringtone, attachment, text, or other peer payload fields in the event.

Suggested change:

- `rust/telepathy-core/src/internal/call/controller/mod.rs`:

```rust
_ => error!(
    event = "call_controller_unexpected_message",
    message_type = ?std::mem::discriminant(&message),
),
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
