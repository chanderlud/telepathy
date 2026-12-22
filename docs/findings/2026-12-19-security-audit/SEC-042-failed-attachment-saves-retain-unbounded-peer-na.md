# SEC-042 — Failed attachment saves retain unbounded peer names in console and forward them to tracing

**Final status (2026-12-22): fixed.** Names are limited to 1 KiB, and the log of a failed save omits them. Branch: `security-3-content`, `security-5-attachments`. Regression test: `a_received_attachment_name_over_the_limit_drops_the_message` in `rust/telepathy-core/tests/core_integration_test/chat.rs`, `a write that fails leaves no file, and its log omits the name` in `test/core/utils/file_utils_native_test.dart`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood medium: The trigger is deterministic once a saved contact has an active direct call and sends a filesystem-invalid overlong attachment name, but those admission and call preconditions limit exposure.; impact medium: Each failed attachment can add attacker-sized data to process-lifetime heap retention and, when enabled, persistent trace output, with repetition available during the call. The demonstrated effect is confined to the victim client; no crash was measured.) |
| Confidence | high: The complete source path is visible and the real public Dart save API reproduced the oversized retained and trace-bound messages with a bounded local dummy input. |
| Fingerprint | `flutter-attachment-name-unbounded-in-save-error-log-and-trace` |
| Review chain | found by GLM 5.4 (h44-flutter-utils) → reproduced by Kimi k3.1-pro (v61) → final check by GLM 5.4 (f151) |
| Coverage units | `lib%2Fcore%2Futils%2Fconsole.dart%23LogConsole%20in-memory%20list :: lib%2Fcore%2Futils%2Fconsole.dart%23unbounded%20log%20list`, `lib%2Fcore%2Futils%2Ffile_utils_native.dart%23sanitizeFileName%20character%20set :: lib%2Fcore%2Futils%2Ffile_utils_native.dart%23sanitizeFileName`, `lib%2Fcore%2Futils%2Ffile_utils_native.dart%23saveAttachment :: lib%2Fcore%2Futils%2Ffile_utils_native.dart%23sanitizeFileName`, `lib%2Fwidgets%2Fchat%2Fmessage_item.dart%23peer%20text%20and%20nickname%20rendering :: lib%2Fwidgets%2Fchat%2Fmessage_item.dart%23Text%20rendering%20of%20peer%20strings` |

## Where the defect is

**Root cause.** Attachment.name has no per-field length bound, sanitizeFileName performs basename and control-character normalization without limiting length, and the failed-write catch interpolates the raw exception containing the peer-controlled path. Console.push and the DebugConsole trace sink accept the resulting message without a per-entry bound.

**Intended behaviour.** A failed peer attachment save should produce a fixed or explicitly bounded diagnostic. Peer-controlled paths must not be retained or forwarded at attacker-chosen length through console and trace logging.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/call/controller/mod.rs` (393) — ProtocolMessage::Chat is accepted during an active direct call and its attachments are forwarded without per-field name validation.
- **propagation** `lib/controllers/chat_controller.dart` (125) — The native receive path automatically calls saveToDownloads with each peer-supplied attachment name.
- **propagation** `lib/core/utils/file_utils_native.dart` (58) — The destination File is built from sanitizeFileName(fileName), which does not impose a length limit.
- **propagation** `lib/core/utils/file_utils_native.dart` (60) — File.writeAsBytes throws for an overlong filesystem component, producing an exception that carries the full destination path.
- **propagation** `lib/core/utils/file_utils_native.dart` (62) — The catch interpolates the raw exception into DebugConsole.error.
- **propagation** `lib/core/utils/console.dart` (36) — The complete message is appended to the unbounded in-memory log list.
- **propagation** `lib/core/utils/console.dart` (15) — The same complete message is forwarded to the configured frontend trace sink.
- **propagation** `lib/main.dart` (43) — reportFrontendErrorsTo binds the sink to logFrontend.
- **sink** `rust/telepathy-core/src/flutter/logging.rs` (44) — The frontend error is emitted in full to tracing and reaches the JSON trace-file layer when that appender is available.

### Evidence
- `rust/telepathy-core/src/internal.rs` (80) — SESSION_MAX_FRAME_LENGTH is 8 MiB; this is the frame-level bound rather than an attachment-name bound.
- `rust/telepathy-core/src/internal/messages.rs` (153) — Attachment.name is an unconstrained String.
- `rust/telepathy-core/src/internal/frontend_events.rs` (33) — The unanswered-chat byte allowance is four maximum-size frames and does not impose a per-name bound on a delivered message.
- `lib/core/utils/file_utils_native.dart` (20) — The sanitizer strips path components and C0 controls but has no length limit.
- `lib/core/utils/file_utils_native.dart` (62) — The raw filesystem exception is interpolated into the error log.
- `lib/core/utils/console.dart` (33) — The console stores Log objects in a plain growable list with no per-entry or aggregate cap.
- `lib/core/utils/console.dart` (15) — Errors are forwarded unchanged to the frontend trace sink.
- `rust/telepathy-core/src/flutter/logging.rs` (55) — The trace appender rotates daily and sets no size or file-count limit.
- `test/sec_attachment_name_log_test.dart` (58) — The committed fail-first test asserts a 1,024-character bound for both the retained console message and the trace-bound message.

## Mechanism

A saved contact in an active direct call can supply an attachment name bounded only by the 8 MiB session frame. Native automatic saving uses the sanitized basename without a length limit. If the write fails, the raw FileSystemException embeds the full path. DebugConsole.error retains that string in its unbounded process-lifetime list and forwards it to logFrontend; where the native trace appender is available, the JSON trace layer writes it to a daily file with no per-entry size or file-count cap. A local test with a 4,096-character dummy name observed a 4,274-character message in both destinations. Repeated failed attachments can therefore drive heap and trace-disk growth beyond the attacker's normal chat authority. No crash or service-wide outage was measured.

## Reproduction (fails on current master)

- Test: `sec_attachment_save_error_logs_bound_peer_controlled_names`
- Files: `test/sec_attachment_name_log_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/sec_attachment_name_log_test.dart
```

- Native interface and input: A saved contact in an active direct call sends a Chat attachment with an overlong name and empty dummy data, causing the victim's automatic native save to fail.

- Payload / fixture: `Attachment.name consists of 'a' repeated 4,096 times and attachment data is empty.`

Observed result: saveToDownloads returned null and produced one console entry and one trace callback. The security assertion failed: Expected: every element(a value less than <1024>); Actual: [4274, 4274]; Which: has value <4274> which is not a value less than <1024> at index 0; Failed saves must not retain or forward an unbounded peer name.

## Conditions

- The attacker is a saved contact whose endpoint is admitted and who has an active direct call with the victim.
- The victim accepts or initiates the direct call; attachment saving then occurs automatically without another confirmation.
- The native downloads directory must be available and the filesystem must reject the name. The reproduction uses Linux and a 4,096-character single-component name. Trace-file growth additionally requires the native rolling file appender to be available.

## Suggested fix

In saveToDownloads, stop interpolating raw filesystem exceptions that contain peer-controlled paths. Emit a fixed diagnostic or explicitly bounded sanitized metadata, and enforce a per-entry message bound before console retention and frontend trace forwarding so future callers cannot reintroduce oversized records. Keep the committed regression test to verify both destinations.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
