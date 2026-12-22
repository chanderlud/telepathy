# SEC-022 — Outgoing attachment retention has no aggregate byte or count limit

**Final status (2026-12-22): fixed.** The composer accepts what one message can carry. Branch: `security-6-local-input`. Regression test: `one paste attaches no more files than a message can carry` in `test/widgets/chat/chat_paste_limits_test.dart`, `the images of one paste share the size limit` in `test/widgets/chat/chat_paste_limits_test.dart`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood low: Needs a user paste into the chat composer during a direct call while the clipboard holds more acceptable images than the composer should retain, a state another local application or clipboard-writing web page must arrange; nothing remote can drive it.; impact low: Growth of the user's own client heap until the draft is removed, the call ends or the app restarts; an out-of-memory crash loses only the unsent draft. No disclosure, persistence or code execution.) |
| Confidence | high: Source shows no aggregate count or byte bound on either ingestion path, and the fail-first widget test reproduces the minimum effect through the real Ctrl+V path with 51 bounded items. |
| Fingerprint | `flutter-chat-attachment-aggregate-unbounded` |
| Review chain | found by GLM 5.4 (h43-flutter) → reproduced by GLM 5.4 (v44) → final check by Kimi k3.1-pro (f143) |
| Coverage units | `lib%2Fcontrollers%2Fchat_input_controller.dart%23file%20picker%20and%20clipboard%20attachment%20ingestion :: local%20file%20and%20clipboard%20bytes%20to%20retained%20outgoing%20ChatMessage%20attachments` |

## Where the defect is

**Root cause.** Nothing accounts for aggregate size between ingestion and retention. handlePaste (lib/controllers/chat_input_controller.dart:215-280) loops over reader.items and each item's formats with no budget, ReadValueX.readFile (lib/core/utils/clipboard_extensions.dart:12) readAll()s every value before the single per-value check at chat_input_controller.dart:236-237, and both addAttachmentMemory (chat_controller.dart:228) and addAttachmentFile (chat_controller.dart:199) append unconditionally. The preview LRU (_maxCachedImages) and the send-time frame check (chat.rs:22) never bound the composer list.

**Intended behaviour.** The composer enforces an aggregate attachment budget of at most 50 attachments and 50 MiB in total, the limits the controller already defines, before retaining bytes from a paste or a pick; it stops ingesting once the budget is exhausted and never holds more than it could send.

### Trace
- **entrypoint** `lib/controllers/chat_input_controller.dart` (215) — A paste (Ctrl+V handler at lines 184-207, which since PR #140 wraps the read in unawaited(reading.then(...)) at lines 197-202, or the paste event at lines 155-160) loops over every clipboard item and, at line 220, every advertised format, with no item or format budget. Other applications write the clipboard.
- **propagation** `lib/core/utils/clipboard_extensions.dart` (12) — file.readAll() buffers the whole value for the format before any size is known or checked.
- **propagation** `lib/controllers/chat_input_controller.dart` (265) — After the only check, the per-value 50 MiB limit at lines 236-237, each accepted image is handed to addAttachmentMemory; no running count or total crosses iterations.
- **sink** `lib/controllers/chat_controller.dart` (228) — attachments.add keeps every accepted value in the outgoing draft, guarded only by the call-generation check at line 213; there is no aggregate count or byte accounting, and the list is released only by explicit removal, call end or a successful send.

### Evidence
- `lib/controllers/chat_input_controller.dart` (220) — The inner format loop: an item advertising several image formats yields one attachment per format, each read separately.
- `lib/controllers/chat_input_controller.dart` (236) — The only size check on the paste path is per value (maxFileSize, 50 MiB, declared at line 236 and compared at line 237) and runs after the full read at line 232; nothing sums across values or items.
- `lib/controllers/chat_controller.dart` (199) — addAttachmentFile appends the whole picked file after compute(_readFileBytes) with no size or aggregate check.
- `lib/controllers/chat_controller.dart` (247) — The 50-entry cap evicts only files preview entries; the corresponding attachments entry and its bytes stay.
- `lib/controllers/chat_controller.dart` (262) — _clear releases the whole conversation and draft when the call ends or changes contact, and clearState can also invoke it; clearInput separately clears the draft, and messageSent removes successfully sent attachments. None of these release paths runs during paste ingestion or bounds the retained list.
- `lib/widgets/chat/chat_widget.dart` (83) — _deliver copies the entire composer list into sentAttachments and hands it to telepathy.buildChat (line 87); on AttachmentsTooLarge messageSent (line 95) is not called, so the composer keeps everything.
- `rust/telepathy-core/src/internal.rs` (560) — build_chat collects every composer attachment into the outgoing ChatMessage with no bound of its own.
- `rust/telepathy-core/src/internal/call/chat.rs` (22) — The only aggregate limit, the 8 MiB session frame check, runs at send time and cannot bound what the composer already retains.
- `test/widgets/chat/sec_chat_attachment_aggregate_test.dart` (198) — Fails on current code: Expected a value <= 50, Actual 51 attachments after one paste (rerun at HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca).
- `test/widgets/chat/sec_chat_attachment_aggregate_test.dart` (212) — Fails on current code: Expected a value <= 52428800, Actual 53477376 bytes (51 MiB) after one paste (rerun at HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca).

## Mechanism

ChatStateController.attachments has no aggregate count or byte budget. ChatInputController.handlePaste iterates every clipboard item and every image format it advertises, fully buffers each value, applies only a per-value 50 MiB check, and appends each accepted value; addAttachmentFile appends whole picked files with no size check at all. The 50-entry preview cap evicts only preview widgets, and the only aggregate limit is Rust's 8 MiB frame check at send time, which rejects the send and leaves everything in the composer. Because other applications write the system clipboard, a clipboard holding more acceptable images than the composer should hold grows Telepathy's retained heap in a single user paste until the draft is removed, the call ends or the app restarts. Reproduced through the real Ctrl+V path: one paste of 51 distinct 1 MiB PNG items, each within the per-file limit, left 51 attachments totalling 51 MiB in the composer.

## Reproduction (fails on current master)

- Tests: `sec_chat_attachment_aggregate caps how many attachments one paste retains`, `sec_chat_attachment_aggregate caps how many bytes one paste retains`
- Files: `test/widgets/chat/sec_chat_attachment_aggregate_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/widgets/chat/sec_chat_attachment_aggregate_test.dart
```

- Native interface and input: Another local application (or, where the platform allows it, a web page with clipboard write access) that controls the system clipboard; the user pastes into Telepathy's chat composer during a direct call. No remote peer is involved.

- Payload / fixture: `51 clipboard items, each a distinct 1 MiB PNG within the 50 MiB per-file limit`

Observed result: Both tests fail on the assertion, after the pre-check that the paste reached the composer passed: 'Expected: a value less than or equal to <50> Actual: <51> one paste must not leave more than 50 attachments in the composer' (test line 198) and 'Expected: a value less than or equal to <52428800> Actual: <53477376> one paste must not leave more than 52428800 bytes of attachments in the composer' (test line 212). Rerun at HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca: 2 failed.

## Conditions

- The user pastes (Ctrl+V or the system paste event) into the chat composer while a direct call is active; addAttachmentMemory drops values when the chat is inactive or the call generation changed.
- The system clipboard holds more individually acceptable image items or formats than the composer should retain; another local application or, where the platform allows it, a clipboard-writing web page controls that content.
- The platform clipboard must deliver the items or formats through super_clipboard; platforms that expose one item still multiply per advertised image format.

## Suggested fix

Give ChatStateController one composer budget (count and total bytes, at most the 50 entries and 50 MiB it already defines) and enforce it before any bytes are retained: addAttachmentMemory and addAttachmentFile reject or report when the next attachment would exceed it, addAttachmentFile checks the file length before reading, and handlePaste stops its item and format loops once the composer is full and consults DataReaderFile.fileSize before readAll.

Suggested changes:

- `lib/controllers/chat_controller.dart`:

```rust
static const int _maxCachedImages = 50;
static const int _maxAttachmentBytes = 50 * 1024 * 1024;

int get _retainedBytes => attachments.fold(
    0, (int sum, (String, Uint8List) a) => sum + a.$2.length);

/// Whether one more attachment of [length] bytes fits the composer.
bool hasRoomFor(int length) =>
    attachments.length < _maxCachedImages &&
    _retainedBytes + length <= _maxAttachmentBytes;

void addAttachmentMemory(String name, Uint8List data,
    {required int generation}) {
  if (!active || generation != _callGeneration) return;
  if (!hasRoomFor(data.length)) return; // report once, retain nothing
  ...
}

Future<void> addAttachmentFile(String name, File file,
    {required int generation}) async {
  ...
  if (!active || generation != _callGeneration) return;
  if (!hasRoomFor(await file.length())) return; // before compute reads it
  ...
}
```

- `lib/controllers/chat_input_controller.dart`:

```rust
// In handlePaste (lib/controllers/chat_input_controller.dart:215-280):
for (final item in reader.items) {
  if (!chatStateController.hasRoomFor(0)) break; // composer is full
  ...
  for (final format in formats) {
    ...
    // Read through getFile and check DataReaderFile.fileSize before
    // readAll(); stop once the composer has no room left.
  }
}
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
