# SEC-021 — Non-image attachments bypass the chat cache bound

**Final status (2026-12-22): fixed.** Attachment records are freed with their message. Branch: `security-5-attachments`. Regression test: `the oldest message goes with its attachment, and later rows keep theirs` in `test/controllers/chat_controller_test.dart`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood medium: Any admitted peer of an active direct call can send the messages using its normal chat authority; it requires only sustained sending of valid uniquely named non-image attachments.; impact low: The growth is per-call metadata (names plus File references) in the local user's application memory, released when the call ends or the chat clears; no bytes, disk, or cross-call effect was demonstrated.) |
| Confidence | high: The source path is short and unambiguous, and the committed fail-first test exercised the public messageReceived path with the production auto-save and observed the bound being exceeded (51 retained file records); flutter analyze --fatal-infos --fatal-warnings reported no issues. |
| Fingerprint | `dart-chat-unbounded-nonimage-metadata` |
| Review chain | found by GLM 5.4 (h43-flutter) → reproduced by abliteration large-v2 (v10) → final check by Kimi k3.1-pro (f143) |
| Coverage units | `lib%2Fcontrollers%2Fchat_controller.dart%23decodeImagePreview :: lib%2Fcontrollers%2Fchat_controller.dart%23image%20cache%20limits`, `lib%2Fcontrollers%2Fchat_controller.dart%23messageReceived%20auto-save :: lib%2Fcontrollers%2Fchat_controller.dart%23auto-save%20to%20Downloads%2FTelepathy` |

## Where the defect is

**Root cause.** _addFile applies _maxCachedImages only to the image branch, while its non-image branch inserts every distinct attacker-controlled name into the same files map without eviction or a separate count limit.

**Intended behaviour.** Peer-controlled attachments, image or not, must not cause unbounded growth of the per-call chat file map: retained file records need an aggregate cardinality bound with eviction of the oldest entries, as the existing 50-image cache already provides for images.

### Trace
- **entrypoint** `lib/controllers/chat_controller.dart` (116) — Accepts a peer ChatMessage and retains it in the per-call messages list.
- **propagation** `lib/controllers/chat_controller.dart` (120) — Iterates every supplied attachment and, after auto-save to Downloads, forwards its raw distinct name to _addFile.
- **sink** `lib/controllers/chat_controller.dart` (252) — Stores each non-image name in files without adding it to _imageKeys or applying any eviction, permitting per-call metadata growth.

### Evidence
- `lib/controllers/chat_controller.dart` (23) — The only explicit cache cardinality is 50 images.
- `lib/controllers/chat_controller.dart` (247) — Eviction is conditional on the image-key list exceeding 50.
- `lib/controllers/chat_controller.dart` (251) — The non-image branch has no corresponding key accounting or limit.
- `lib/controllers/chat_controller.dart` (262) — The aggregate map is released by _clear rather than by an insertion-time bound.
- `rust/telepathy-core/src/types.rs` (194) — clear_attachments truncates attachment data but leaves attachment names in the retained message.
- `rust/telepathy-core/src/internal.rs` (80) — The 8 MiB transport limit applies per frame and does not bound the number of valid frames or unique names per call.
- `test/sec_chat_nonimage_metadata_test.dart` (84) — Fail-first test delivering 51 uniquely named one-byte non-image attachments through messageReceived; it fails with files.length 51 against the bound of 50.

## Mechanism

An admitted peer in an active direct call can send uniquely named non-image attachments that all remain in ChatStateController.files for the life of the call. The 50-entry eviction policy tracks only image names, so repeated small valid messages grow retained filename and File metadata without an aggregate bound. The affected resource is the local user's application memory; ending or clearing the call releases the map. A fail-first test delivered 51 one-byte uniquely named .txt attachments through the public messageReceived path and observed all 51 retained, over the intended bound of 50, on master 4b98197d and again at HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca (master e6b42c33 merged).

## Reproduction (fails on current master)

- Test: `sec_chat_file_map_is_bounded_for_non_image_attachments`
- Files: `test/sec_chat_nonimage_metadata_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/sec_chat_nonimage_metadata_test.dart
```

- Native interface and input: An admitted peer of an active direct call sends many small valid Chat messages, each with one uniquely named one-byte non-image attachment, growing the local user's in-app chat file map without bound for the life of the call.

- Payload / fixture: `51 ChatMessage frames, each with one one-byte attachment named file-00.txt through file-50.txt`

Observed result: Red run failed: Expected: a value less than or equal to <50> Actual: <51> Which: is not a value less than or equal to <50> - uniquely named non-image attachments must not keep more file records than the chat cache bound (test/sec_chat_nonimage_metadata_test.dart:84; full output in SEC-021-run.txt). Rerun at HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca: 1 failed, 0 passed.

## Conditions

- The sender is an admitted peer of an active direct call (a saved contact with the design's normal chat authority); no additional trust is assumed.
- Each message carries at least one attachment with a distinct non-image name (for example .txt) that auto-saves successfully, and the call stays active while the entries accumulate.

## Suggested fix

Bound the retained chat file map as a whole, not just image previews: in ChatStateController._addFile, track every cached file key in a single LRU list (or add an equivalent non-image key list) and apply the existing 50-entry eviction to it, so peer-paced uniquely named non-image attachments evict the oldest entries the same way images already do. Clear the added tracking in _clear alongside _imageKeys.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
