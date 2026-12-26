# SEC-004 — Peer attachment auto-save overwrites existing files in Downloads/Telepathy

**Final status (2026-12-22): fixed.** A taken file name gets a number. Branch: `security-5-attachments`. Regression test: `a file that is already there is never replaced` in `test/core/utils/file_utils_native_test.dart`, `two messages with one attachment name get a file each` in `test/controllers/chat_controller_test.dart`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood medium: Needs an admitted contact in an active direct call, which is ordinary for contacts, and a same-named file in Downloads/Telepathy; any file the contact sent earlier qualifies and its name is known to them. Blind guessing of other contacts' files is impractical because honest senders append a timestamp, and the new message is visible in the chat, so this is not a drive-by attack.; impact medium: Silent integrity loss for files inside Downloads/Telepathy only: a previously received document, or one the user placed there, is replaced with attacker-chosen content and the original is gone. No directory escape, no code execution, no confidentiality loss.) |
| Confidence | high: Every trace line was read in the worktree, the Rust side passes names verbatim, no collision control exists on the path, and the minimum effect was reproduced through the real messageReceived entrypoint with a fail-first test whose failure text shows the replaced content. |
| Fingerprint | `dart-attachment-autosave-overwrite` |
| Review chain | found by Kimi k3.1-pro (h7-attach), GLM 5.4 (h44-flutter-utils) → reproduced by GLM 5.4 (v09) → final check by Kimi k3.1-pro (f143) |
| Coverage units | `lib%2Fcontrollers%2Fchat_controller.dart%23messageReceived%20auto-save :: lib%2Fcontrollers%2Fchat_controller.dart%23auto-save%20to%20Downloads%2FTelepathy`, `lib%2Fcore%2Futils%2Ffile_utils_native.dart%23saveAttachment :: lib%2Fcore%2Futils%2Ffile_utils_native.dart%23sanitizeFileName`, `lib%2Fcore%2Futils%2Ffile_utils_native.dart%23saveAttachment :: lib%2Fcore%2Futils%2Ffile_utils_native.dart%23sanitizeFileName` |

## Where the defect is

**Root cause.** saveToDownloads (lib/core/utils/file_utils_native.dart:58-60) treats a sanitized peer basename as sufficient destination safety. It joins Downloads/Telepathy with that name and calls File.writeAsBytes with the default FileMode.write, which truncates an existing file; there is no exists() check, unique-name allocation, or exclusive-create mode, and the receive path (lib/controllers/chat_controller.dart:125) invokes it automatically for every attachment before any user action.

**Intended behaviour.** A peer-controlled attachment name may choose the basename of a new file in Downloads/Telepathy, but it must never designate an existing file: a collision should produce a new, uniquely named file (as the app's own outgoing attachments do) or be declined or prompted, so an existing local file changes only by the user's action.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/call/controller/mod.rs` (393) — A ProtocolMessage::Chat frame from the peer of the active direct call is decoded in the select loop and, since PR #140, handed to FrontendEvents::chat (self.events.chat(&chat_backlog, ChatMessage {...}) at lines 394-399), whose detached dispatcher invokes callbacks.message_received with attachment names and bytes straight from the wire; Rust never normalizes the names.
- **propagation** `lib/controllers/chat_controller.dart` (116) — Registered as the Rust messageReceived callback (lib/main.dart:257); receives the peer's ChatMessage and iterates its attachments, which ChatMessage::attachments() in rust/telepathy-core/src/types.rs:186 returns verbatim.
- **propagation** `lib/controllers/chat_controller.dart` (125) — Calls saveToDownloads with each attachment's bytes and raw peer name on receipt, before any local user action.
- **propagation** `lib/core/utils/file_utils_native.dart` (58) — Joins Downloads/Telepathy with sanitizeFileName(fileName); an ordinary name such as notes.txt survives sanitization unchanged and no exists() check or unique-name selection follows.
- **sink** `lib/core/utils/file_utils_native.dart` (60) — file.writeAsBytes(fileBytes) runs with the default FileMode.write, which truncates an existing file, so a same-named file in Downloads/Telepathy is replaced by the peer's bytes.

### Evidence
- `lib/core/utils/file_utils_native.dart` (18) — sanitizeFileName normalizes separators and reduces the peer name to p.basename(...) with control characters stripped: it prevents directory escape but keeps ordinary basenames, so the peer still chooses the destination file name.
- `lib/core/utils/file_utils_native.dart` (58) — The final path is Downloads/Telepathy/<peer basename>; nothing between this line and the write checks for an existing file, allocates a unique name, or asks the user.
- `lib/core/utils/file_utils_native.dart` (60) — writeAsBytes is called without a FileMode argument; Dart's default FileMode.write truncates and overwrites an existing file.
- `lib/controllers/chat_controller.dart` (125) — The receive path auto-saves every attachment immediately; Copy and View in Folder are the only user-driven file actions and are not involved.
- `lib/controllers/chat_controller.dart` (172) — Outgoing attachments get a -<milliseconds> suffix so their names stay unique (same pattern at lines 215-226): the uniqueness convention the incoming path lacks.
- `rust/telepathy-core/src/types.rs` (186) — ChatMessage::attachments() returns each peer attachment's name and bytes unchanged to Dart.
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (394) — The Chat arm forwards the decoded text and attachments to FrontendEvents::chat unchanged; the forwarder only sequences and bounds deliveries to the frontend and does not touch names or bytes.
- `PRIVACY.md` (19) — Stated policy: received attachments are saved to Downloads and remain there until deleted; a peer silently replacing one contradicts the owner's documented behavior.
- `test/sec_attachment_autosave_overwrite_test.dart` (104) — Fail-first test through ChatStateController.messageReceived: after a pre-existing Downloads/Telepathy/notes.txt holding LOCAL and a peer attachment named notes.txt with bytes PEER, the assertion that notes.txt still reads LOCAL fails on master 4b98197d and again at HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca with Actual: 'PEER'.

## Mechanism

During an active direct call, every attachment in an admitted peer's chat message is auto-saved to Downloads/Telepathy under the peer's sanitized basename. The save never checks for an existing file and writes in truncating mode, so a peer who names an attachment like a file already in that directory replaces that file's content with bytes of their choice, with no prompt and no user action. sanitizeFileName still confines the write to Downloads/Telepathy (no traversal); the effect is silent replacement of existing files there, typically earlier auto-saved attachments whose names the peer knows, or files the user placed in that directory. Reproduced on master 4b98197d and again at HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca (master e6b42c33 merged into the audit branch) with test/sec_attachment_autosave_overwrite_test.dart. PR #140 moved the Rust receive path onto a detached frontend-events forwarder but left the Dart save path and the write unchanged.

## Reproduction (fails on current master)

- Test: `sec_attachment_autosave_overwrite`
- Files: `test/sec_attachment_autosave_overwrite_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/sec_attachment_autosave_overwrite_test.dart
```

- Native interface and input: A saved contact in an active direct call with the victim sends a chat message whose attachment carries the name of a file already in the victim's Downloads/Telepathy directory and the bytes they want that file to hold; the file is replaced when the message arrives.

- Payload / fixture: `Chat message 'updated notes' with one attachment: name 'notes.txt', bytes 'PEER' (0x50 0x45 0x45 0x52)`; `Control: chat message 'here is the first one' with one attachment: name 'fresh.txt', bytes 'PEER'`

Observed result: Expected: 'LOCAL' Actual: 'PEER' ... a peer-chosen attachment name must not replace an existing file in Downloads/Telepathy (test/sec_attachment_autosave_overwrite_test.dart:104). The pre-existing notes.txt was truncated and replaced by the peer's bytes with no user action, after the fresh.txt harness check passed. Rerun at HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca: 1 failed, 0 passed.

## Conditions

- The sender is an admitted peer of an active direct call (a saved contact the user is in a call with); Rust delivers Chat only inside an active direct call, so an unknown endpoint cannot reach this path.
- None on receipt: the save happens when the message arrives. The user only has to be in a call with the contact.
- A file with the peer's chosen basename already exists in the platform Downloads/Telepathy directory; otherwise the peer merely creates a new file, which is the intended auto-save.
- Native desktop and mobile builds (dart:io path). The web build triggers a browser download and leaves collision handling to the browser.

## Suggested fix

In saveToDownloads (lib/core/utils/file_utils_native.dart:58-60) make the destination a new file: after sanitizing, if the target path exists, allocate a unique name (for example the -<milliseconds> suffix chat_controller.dart:166-177 already uses for outgoing attachments, or notes-1.txt) or open with FileMode.writeOnlyExclusive and retry with a new name on a collision. Keep sanitizeFileName as the traversal control. Optionally add path_provider_platform_interface to dev_dependencies so the test can drop its depend_on_referenced_packages ignore.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
