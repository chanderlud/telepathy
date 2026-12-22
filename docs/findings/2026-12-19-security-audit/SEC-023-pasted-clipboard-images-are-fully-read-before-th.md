# SEC-023 — Pasted clipboard images are fully read before the 50 MiB per-item check

**Final status (2026-12-22): fixed.** A paste stops reading at the limit. Branch: `security-6-local-input`. Regression test: `an image that reports too large a size is not read` in `test/widgets/chat/chat_paste_limits_test.dart`, `an image of unknown size is read only up to the limit` in `test/widgets/chat/chat_paste_limits_test.dart`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood low: Requires a user paste of an image over 50 MiB that another local application or a web page placed on the clipboard; the item is still rejected, so the gain is a transient allocation in the user's own client.; impact low: Transient memory use up to the pasted image's full size, above the advertised 50 MiB cap, confined to the local client; nothing is retained or sent, and termination on a constrained device was not demonstrated and was deliberately not attempted.) |
| Confidence | high: The source path is unambiguous and the fail-first test demonstrates that readAll runs on a file that already reports an over-limit size; the actual memory pressure follows from the code path and was not measured. |
| Fingerprint | `flutter-chat-clipboard-read-all-before-limit` |
| Review chain | found by GLM 5.4 (h43-flutter) → reproduced by GLM 5.4 (v43) → final check by Kimi k3.1-pro (f143) |
| Coverage units | `lib%2Fcontrollers%2Fchat_input_controller.dart%23file%20picker%20and%20clipboard%20attachment%20ingestion :: local%20file%20and%20clipboard%20bytes%20to%20retained%20outgoing%20ChatMessage%20attachments` |

## Where the defect is

**Root cause.** lib/core/utils/clipboard_extensions.dart:12 awaits file.readAll() with no bound, and lib/controllers/chat_input_controller.dart:232-237 awaits that future before applying its only per-item length check; DataReaderFile.fileSize, getStream() and ReadProgress.cancel() are never used, so the 50 MiB limit can only reject an item after all of its bytes have been buffered.

**Intended behaviour.** A pasted clipboard image whose reported or accumulated size exceeds 50 MiB is rejected before its bytes are buffered beyond the limit (consult fileSize first, otherwise stream and stop at the limit), and nothing of it is retained in the composer.

### Trace
- **entrypoint** `lib/controllers/chat_input_controller.dart` (211) — Receives the system ClipboardReader (from Ctrl+V in _onKeyEvent, lines 184-207, or the web _onPasteEvent, lines 155-160) and iterates every item and every supported image format; the content was written by whatever application or page last owned the clipboard.
- **propagation** `lib/controllers/chat_input_controller.dart` (232) — await item.readFile(format as FileFormat) is issued for png, jpeg, gif, webp, bmp and tiff while the controller holds no byte count for the item.
- **propagation** `lib/core/utils/clipboard_extensions.dart` (10) — getFile(format, (file) async {...}) hands the controller's future to the DataReaderFile callback, where file.fileSize is already available.
- **sink** `lib/core/utils/clipboard_extensions.dart` (12) — await file.readAll() buffers the complete clipboard file with no maximum or early rejection; the 50 MiB check on bytes.length runs only after this returns.

### Evidence
- `lib/controllers/chat_input_controller.dart` (236) — The only per-item limit, bytes.length > maxFileSize (50 MiB, declared at line 236 and compared at line 237), is evaluated after await item.readFile has completed at line 232.
- `lib/core/utils/clipboard_extensions.dart` (12) — file.readAll() is unconditional; fileSize is never read and getStream() or cancellation are not used.
- `test/widgets/chat/chat_paste_race_test.dart` (56) — The repository's existing DataReaderFile test double exposes fileSize, which the production reader never consults.
- `rust/telepathy-core/src/internal/call/chat.rs` (22) — The 8 MiB frame check runs in send_chat at send time, downstream of the Dart read, and cannot bound it.
- `test/widgets/chat/sec_clipboard_paste_read_all_before_limit_test.dart` (173) — Red assertion: readAll was called on a clipboard file that already reports 50 MiB + 1 (commit 02101d00); the rerun at HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca fails with Expected: <0> Actual: <1>.

## Mechanism

A paste of a png/jpeg/gif/webp/bmp/tiff item from the system clipboard into the Telepathy composer goes through ChatInputController.handlePaste, which awaits ReadValueX.readFile and only afterwards compares bytes.length with 50 MiB. ReadValueX.readFile calls DataReaderFile.readAll() unconditionally: the fileSize metadata the interface exposes is never consulted, and no bounded stream or cancellation is used, so the per-item limit is enforced after the whole item has been materialized. Whatever application or web page last wrote the clipboard controls that item, and the user must paste it during a direct call. With super_clipboard 0.9.1 the streamed DataReaderVirtualFileAdapter accumulates readNext() chunks into an unbounded BytesBuilder, which a size check before reading would prevent; for plain clipboard formats the dependency's getDataForFormat has already delivered the whole value through the platform channel before onFile runs, so there the limit can only reject after the allocation. The over-limit image is still rejected from the composer, so nothing is retained or sent to a peer, and the cost is a transient allocation in the user's own client. Reproduced with a fail-first widget test whose fake clipboard file reports fileSize 52,428,801 and counts readAll calls: on master 4b98197d and again at HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca (master e6b42c33 merged) readAll runs once (Expected <0>, Actual <1>). No memory exhaustion was attempted or measured.

## Reproduction (fails on current master)

- Tests: `sec_paste_rejects_an_over_limit_clipboard_image_without_reading_it`, `sec_paste_reads_and_attaches_a_clipboard_image_within_the_limit`
- Files: `test/widgets/chat/sec_clipboard_paste_read_all_before_limit_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/widgets/chat/sec_clipboard_paste_read_all_before_limit_test.dart
```

- Native interface and input: Another local application or a web page that can write the system clipboard, waiting for the user to paste into a Telepathy call's composer; no remote peer is involved and the data never leaves the device.

- Payload / fixture: `A PNG clipboard item whose DataReaderFile reports fileSize 52,428,801 (50 MiB + 1); its readAll is a counter that refuses to allocate, so no large buffer is needed to prove the read happens before the`

Observed result: sec_paste_rejects_an_over_limit_clipboard_image_without_reading_it fails with Expected: <0> Actual: <1> at test line 173: 'an image that reports more than the per-item limit must be rejected before any of its bytes are read' (readAllCalls). The control sec_paste_reads_and_attaches_a_clipboard_image_within_the_limit passes, so the failure is specific to the over-limit size. Rerun at HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca: 1 failed, 1 passed.

## Conditions

- The user pastes (Ctrl+V in the focused composer, or the browser paste event on web) while a direct call is active.
- The system clipboard holds a png, jpeg, gif, webp, bmp or tiff item larger than 50 MiB, written by another local application or by a web page with a user gesture.
- super_clipboard 0.9.1 and super_native_extensions 0.9.1: DataReaderVirtualFileAdapter.readAll accumulates readNext() chunks without a bound for streamed items, while ItemDataReader.getFile delivers plain formats whole through getDataForFormat before onFile runs.
- A platform with a system clipboard (SystemClipboard.instance non-null); the memory cost equals the pasted image size and only matters on a memory-constrained device.

## Suggested fix

Enforce the per-item limit before materializing a pasted file. In lib/core/utils/clipboard_extensions.dart:8 give ReadValueX.readFile a maxBytes argument: complete with null (or an error) when file.fileSize is known and exceeds it, otherwise read file.getStream() incrementally, stop as soon as the accumulated length exceeds maxBytes, close the file and cancel the ReadProgress. In lib/controllers/chat_input_controller.dart:232 pass the 50 MiB limit and treat an over-limit result exactly like the current length rejection. For plain clipboard formats super_clipboard's getDataForFormat still materializes the value before onFile runs, so the pre-read check removes only the Dart-side copy there; a complete bound for those formats would need a size-aware API from the dependency or accepting the transient cost.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
