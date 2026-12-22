# SEC-025 — Web attachment download uses the raw peer-supplied filename

**Final status (2026-12-22): fixed.** Web downloads use the sanitized name. The test runs in Chrome in CI. Branch: `security-5-attachments`. Regression test: `a download is offered under the sanitized name` in `test/core/utils/file_utils_web_test.dart`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood medium: An admitted contact can choose the name in an ordinary chat attachment during an active direct call, and the web receive path invokes the download automatically. The contact, active-call, and web-build requirements limit exposure.; impact low: The demonstrated effect is loss of application-side filename normalization at the browser API boundary. No filesystem write outside the browser's download handling, code execution, or saved-path traversal was demonstrated, and browser-side normalization may further contain the value.) |
| Confidence | high: The complete current source path and baseline diff were checked. FrontendEvents changes callback delivery but not attachment names, the web sink is unchanged, and the production web function reproduced the raw value on a real browser anchor in v55. Confidence remains limited to that observed boundary result. |
| Fingerprint | `lib/core/utils/file_utils_web.dart:saveToDownloads-unsanitized-download-name` |
| Review chain | found by GLM 5.4 (h44-flutter-utils) → also reported by wave 10 hunters → reproduced by Kimi k3.1-pro (v20) → final check by GLM 5.4 (f144) |
| Coverage units | `lib%2Fcore%2Futils%2Ffile_utils_web.dart%23HTMLAnchorElement.download%20assigned%20the%20raw%20peer%20filename :: lib%2Fcore%2Futils%2Ffile_utils_native.dart%23sanitizeFileName`, `lib%2Fcore%2Futils%2Ffile_utils_web.dart%23download%20Blob :: lib%2Fcore%2Futils%2Ffile_utils_native.dart%23sanitizeFileName` |

## Where the defect is

**Root cause.** The web implementation of saveToDownloads assigns fileName directly to HTMLAnchorElement.download at lib/core/utils/file_utils_web.dart:30. ChatStateController.messageReceived passes attachment.$1 unchanged at lib/controllers/chat_controller.dart:122, and the conditional export selects the web implementation. The sanitizeFileName control used by native saves is not called anywhere on the web path.

**Intended behaviour.** Before any peer-supplied attachment name reaches a download API, reduce it to a safe basename with no path separators, traversal segments, or control characters, and use a generated fallback for an empty or dot-only result. Web and native saves must enforce the same filename invariant.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/session/mod.rs` (525) — read_message receives a length-delimited peer session frame and decodes it into ProtocolMessage, including Chat attachment names.
- **propagation** `rust/telepathy-core/src/internal/call/controller/mod.rs` (393) — The DirectCall Chat branch now uses FrontendEvents.chat but constructs ChatMessage with the received attachments unchanged and still performs no filename transformation.
- **propagation** `lib/main.dart` (257) — FlutterCallbacks wires the Rust messageReceived callback to ChatStateController.messageReceived.
- **propagation** `lib/controllers/chat_controller.dart` (122) — For each received attachment, the web branch calls saveToDownloads with attachment.$1 unchanged.
- **sink** `lib/core/utils/file_utils_web.dart` (30) — The raw peer-supplied fileName is assigned to the anchor download attribute at the application-to-browser boundary.

### Evidence
- `rust/telepathy-core/src/internal/session/mod.rs` (529) — ProtocolMessage.read_from_buffer decodes the peer session frame at line 529; no attachment-name normalization occurs here.
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (394) — FrontendEvents.chat receives ChatMessage with the received attachments at lines 394-399. The callback delivery change does not normalize their names.
- `lib/controllers/chat_controller.dart` (122) — The web receive path passes attachment.$1 directly to saveToDownloads.
- `lib/core/utils/file_utils.dart` (16) — The conditional export selects file_utils_web.dart when dart:io is unavailable on web.
- `lib/core/utils/file_utils_web.dart` (30) — The fileName argument is assigned directly to HTMLAnchorElement.download.
- `lib/core/utils/file_utils_native.dart` (18) — The native sibling normalizes both separator styles at line 18, takes a basename, and strips U+0000 through U+001F control characters at lines 19-20.
- `test/sec_web_download_filename_test.dart` (67) — The regression test requires the browser anchor to receive report.txt after production web save handles a name containing traversal segments and U+0001. The v55 rerun failed at this assertion with the raw name.

## Mechanism

On the current web build, an admitted peer attachment name still reaches HTMLAnchorElement.download without application-side basename reduction or control-character removal. The native implementation applies both controls. The v55 Chrome reproduction again observed traversal segments and a control character unchanged on the real anchor. This establishes the application-to-browser control gap and does not claim that the browser permits filesystem traversal.

## Reproduction (fails on current master)

- Test: `sec_web_download_name_is_sanitized_before_anchor_download`
- Files: `test/sec_web_download_filename_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/sec_web_download_filename_test.dart
```

- Native interface and input: An admitted contact in an active direct call chooses an attachment name delivered to a victim using the Telepathy web build.

- Payload / fixture: `Dummy bytes [1, 2, 3] with attachment name x/../../../re\u0001port.txt, where \u0001 denotes the single U+0001 control character.`

Observed result: The v55 run exited 1 at test/sec_web_download_filename_test.dart:67 with Expected: report.txt and an actual value retaining x/../../../ and the U+0001 control character. The real anchor download attribute therefore remained unsanitized. The test stopped at this boundary observation and did not infer the browser final on-disk filename.

## Conditions

- The attacker is an admitted contact sending chat within an active direct call; an unknown unadmitted peer cannot reach this path.
- The victim must have an active direct call with the peer. Each received attachment is then passed to the browser download path without an attachment-specific prompt.
- The victim runs the Telepathy web build in a browser supporting Blob downloads and HTMLAnchorElement.download.
- The attachment metadata contains a peer-chosen name with separators, traversal segments, or control characters.

## Suggested fix

Move filename reduction into a platform-neutral Dart helper and call it at the web sink before assigning HTMLAnchorElement.download; reuse the same helper from the native implementation. Normalize both separator styles, take the basename with a platform-independent POSIX path context, remove control characters, and generate a fallback for empty or dot-only results. Keep test/sec_web_download_filename_test.dart as the web regression test and retain the native sanitizer tests.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
