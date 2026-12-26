# SEC-009 — Saved contact can grow the Dart in-memory log list without bound

**Final status (2026-12-22): fixed.** The console keeps 1,000 entries of 4,096 characters. Branch: `security-3-content`. Regression test: `the console keeps the newest entries in order` in `test/core/utils/console_test.dart`, `a longer entry is cut without splitting a character` in `test/core/utils/console_test.dart`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood medium: The attacker needs saved-contact admission and an idle native session with warnings enabled. Those are normal default conditions, and afterward each unexpected frame adds an entry without user interaction; room-only peers cannot repeat within one session.; impact medium: Peer-controlled strings and entry objects remain in one local client's memory for the process lifetime, allowing sustained memory growth that can degrade availability or require restart. The evidence does not establish code execution, data compromise, or impact to a shared service.) |
| Confidence | high: Every current source hop, release filter, session continuation, frame bound, and room-only exception was checked directly. The real Console API again failed the security-bound assertion with 1,001 retained entries in v55, and the baseline-to-HEAD diff adds no retention control. |
| Fingerprint | `lib-core-utils-console-unbounded-log-list` |
| Review chain | found by GLM 5.4 (h44-flutter-utils) → reproduced by Kimi k3.1-pro (v05) → final check by GLM 5.4 (f144) |
| Coverage units | `lib%2Fcore%2Futils%2Fconsole.dart%23LogConsole%20in-memory%20list :: lib%2Fcore%2Futils%2Fconsole.dart%23unbounded%20log%20list` |

## Where the defect is

**Root cause.** Console.push unconditionally appends each message to the global logs list without a count limit, aggregate byte budget, per-entry truncation, or eviction, and main.dart forwards every Rust log-stream line to that sink. The idle session's whole-message Debug logging gives an admitted contact direct control over retained content and entry cardinality.

**Intended behaviour.** The production log sink should retain only a fixed maximum number of entries and enforce per-entry and aggregate size budgets, evicting old entries as new ones arrive. Unexpected peer messages should be logged by metadata such as kind and payload lengths rather than by dumping complete peer-controlled byte arrays.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/session/idle.rs` (233) — A frame decoded from an admitted peer enters session_inner through read_session_message. Admission remains limited to contacts or room members, and repeated pacing requires a normal saved contact because room-only sessions stop after one iteration.
- **propagation** `rust/telepathy-core/src/internal/session/idle.rs` (324) — The catch-all arm still emits session_message_unexpected with ?message, Debug-formatting the complete peer-controlled ProtocolMessage, then returns Ok(true). A normal non-room-only session loops again.
- **propagation** `rust/telepathy-core/src/flutter/logging.rs` (103) — DartLogWrite.send_line still sends every nonempty formatted line to the registered Dart StreamSink. The default release filter enables telepathy_core warnings.
- **propagation** `lib/main.dart` (40) — The application subscribes to createLogStream and forwards every received line to DebugConsole.log.
- **propagation** `lib/core/utils/console.dart` (10) — DebugConsole.log passes each Rust log-stream message unchanged to global console.push with type log.
- **sink** `lib/core/utils/console.dart` (35) — Console.push allocates a Log and unconditionally appends it to global logs. No production path caps, trims, evicts, or clears that list, so entries remain for the app lifetime.

### Evidence
- `rust/telepathy-core/src/internal/session/connect.rs` (45) — Incoming admission obtains the remote endpoint ID at line 45, looks up a saved contact, and checks room admission when no contact exists at lines 56-77. Unknown peers are closed.
- `rust/telepathy-core/src/internal/session/idle.rs` (136) — The outer loop matches the result with contact.is_room_only at line 136. Ok(true) ends room-only sessions but continues normal sessions at lines 140-146, preserving the repeatable saved-contact path.
- `rust/telepathy-core/src/internal/session/idle.rs` (234) — Line 234 Debug-formats every read result at info, while the release-reachable catch-all warning at line 324 Debug-formats an unexpected message and returns Ok(true).
- `rust/telepathy-core/src/internal/messages.rs` (59) — ProtocolMessage derives Debug at line 59. Chat contains text and attachments at lines 87-90, and Attachment.data is Vec<u8> at lines 152-155, so whole-message formatting includes peer bytes.
- `rust/telepathy-core/src/internal/session/bootstrap.rs` (496) — The session codec enforces SESSION_MAX_FRAME_LENGTH at lines 496 and 500. internal.rs:80 defines it as 8 MiB. This remains a per-frame bound only.
- `rust/telepathy-core/src/flutter/logging.rs` (143) — DEBUG_FILTER and RELEASE_FILTER at lines 22-23 retain telepathy_core=debug and telepathy_core=warn respectively. The native Dart layer is installed at lines 166-201, while wasm uses WASMLayer at line 151.
- `lib/core/utils/console.dart` (33) — The global Console stores mutable List<Log> logs at line 33. push at lines 35-37 always appends, and getLogs only reads or filters retained entries.
- `lib/screens/settings/logs.dart` (20) — The settings screen reads console.getLogs and renders the retained list, confirming that these entries are application state rather than a transient stream.
- `test/sec_console_log_bound_test.dart` (13) — The regression test drives real Console.push 1,001 times with 1 KiB dummy messages and asserts at line 13 that at most 1,000 entries remain. The v55 rerun failed with an actual length of 1,001.

## Mechanism

On a native non-wasm client using the default release log filter, a saved contact on a non-room-only idle session can send repeated unexpected ProtocolMessage frames. Each message is Debug-formatted in full at warn level, forwarded to Dart, and appended to the process-lifetime Console.logs list. The normal session loop continues after each message, so the contact controls both the number and size of retained entries. The 8 MiB frame limit bounds one input frame but not aggregate retention, and attachment bytes can expand into a much larger Debug string. Continued input can degrade or exhaust the local client's memory until restart; no shared-service impact is claimed.

## Reproduction (fails on current master)

- Test: `sec_console_log_list_is_bounded`
- Files: `test/sec_console_log_bound_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/sec_console_log_bound_test.dart
```

- Native interface and input: A dummy saved contact on an established idle session can pace small valid unexpected Chat frames; the bounded regression fixture represents their resulting formatted log lines by calling the real Console.push sink with dummy messages. The peer-to-log transport path is established by the cited source, while the executed assertion measures retention at the vulnerable sink.

- Payload / fixture: `1,001 calls to Console.push, each carrying a 1,024-character ASCII dummy message and type log`

Observed result: The v55 command exited 1 at test/sec_console_log_bound_test.dart:13 with Expected: a value less than or equal to <1000>; Actual: <1001>, and the reason Console must evict old entries instead of retaining unbounded logs. This again demonstrates retention past the security bound. No OOM was attempted.

## Conditions

- The attacker must be a saved contact admitted to a normal non-room-only session. Unknown peers are rejected, and a room-only session ends after the unexpected-message iteration.
- The contact sends a valid but unexpected ProtocolMessage, such as Chat, while the session is idle rather than in the call state that handles that message.
- The client runs a native non-wasm build with the Dart log stream subscribed and a filter that enables the warning. The default release filter qualifies; a custom filter that suppresses it prevents this path.
- No per-message user interaction is required after the saved contact's session is established.

## Suggested fix

Enforce retention centrally in Console.push: truncate each retained message to a fixed character or byte budget and evict the oldest entries before append so both entry count and aggregate retained size stay within fixed limits. Keep sec_console_log_list_is_bounded and add cases for per-entry and aggregate budgets. At idle.rs:234 and idle.rs:324, log message kind and payload lengths instead of complete ProtocolMessage Debug output to avoid large transient formatting and peer payload disclosure in logs.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
