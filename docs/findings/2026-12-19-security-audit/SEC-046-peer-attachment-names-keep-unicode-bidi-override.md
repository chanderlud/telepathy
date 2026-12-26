# SEC-046 — Peer attachment names keep Unicode bidi overrides, so a saved .exe is shown as invoiceexe.pdf in the chat row and on disk

**Final status (2026-12-22): fixed.** Text direction marks are removed. Branch: `security-5-attachments`. Regression test: `control characters and text direction marks are removed` in `test/core/utils/file_name_test.dart`, `the row of a received file ends in its real extension` in `test/widgets/chat/received_attachment_test.dart`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood low: Needs a malicious saved contact during an active direct call, a peer the design already lets send any attachment, and the user to judge the file by its name and open it from Downloads; the gain over that authority is the deceptive rendering alone.; impact medium: An untrusted peer file is auto-saved and shown in the chat with an extension other than the real one (a .exe displayed as invoiceexe.pdf), defeating the user's judgment of the file before opening it; a user who opens it from the file manager runs the executable. Confined to the local user and one file, with OS protections still in the way.) |
| Confidence | high: Every hop is read from source and the three red tests reproduce the result through the real receive path and the real text layout; the only unobserved element is how Explorer and Finder render the saved name, which does not affect the defect. |
| Fingerprint | `flutter-attachment-filename-bidi-override-extension-spoof` |
| Review chain | found by GLM 5.4 (h44-flutter-utils) → reproduced by GLM 5.4 (v62) → final check by Kimi k3.1-pro (f150) |
| Coverage units | `lib%2Fcore%2Futils%2Ffile_utils_native.dart%23sanitizeFileName%20character%20set :: lib%2Fcore%2Futils%2Ffile_utils_native.dart%23sanitizeFileName`, `lib%2Fwidgets%2Fchat%2Fmessage_item.dart%23peer%20text%20and%20nickname%20rendering :: lib%2Fwidgets%2Fchat%2Fmessage_item.dart%23Text%20rendering%20of%20peer%20strings` |

## Where the defect is

**Root cause.** sanitizeFileName strips only C0 controls (lib/core/utils/file_utils_native.dart:20); nothing on the path from ProtocolMessage::Chat to File.writeAsBytes or to the chat row rejects or strips Unicode bidi formatting characters, which have no legitimate use in a file name. The chat row additionally renders the raw peer name (lib/controllers/chat_controller.dart:131 keys the file map by it, lib/widgets/chat/attachment_list.dart:59 prints it) rather than the saved name, so fixing the sanitizer alone would leave the on-screen spoof in place.

**Intended behaviour.** A peer-supplied attachment name must be reduced to a basename that displays the extension the saved bytes really have: no Unicode bidi formatting character may reach the file on disk or the chat row, while ordinary Unicode letters keep passing (test/core/utils/file_utils_native_test.dart:33-36).

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/call/controller/mod.rs` (393) — ProtocolMessage::Chat { text, attachments } is read from the session stream of the active call's peer and its attachment names are copied verbatim into the ChatMessage emitted to the frontend; no layer checks a name.
- **propagation** `lib/main.dart` (257) — The Rust chat callback is wired directly to ChatStateController.messageReceived.
- **propagation** `lib/controllers/chat_controller.dart` (125) — Every received attachment is auto-saved: the raw peer name attachment.$1 goes to saveToDownloads before the user has done anything.
- **propagation** `lib/core/utils/file_utils_native.dart` (20) — p.basename(normalized).replaceAll(RegExp(r'[\x00-\x1f]'), '') is the only character filter; U+202A-U+202E, U+2066-U+2069, U+200E, U+200F and U+061C pass through unchanged and the fallback at lines 22-23 covers only '', '.' and '..'.
- **propagation** `lib/core/utils/file_utils_native.dart` (60) — file.writeAsBytes creates Downloads/Telepathy/invoice<U+202E>fdp.exe: the real extension is .exe, the name reads as invoiceexe.pdf under the bidi algorithm.
- **propagation** `lib/controllers/chat_controller.dart` (131) — _addFile(attachment.$1, file, attachment.$2) keys the chat's file map by the raw peer name, so the row shows the name with the override.
- **propagation** `lib/widgets/chat/message_item.dart` (25) — message.attachments() and the files map are handed to AttachmentList unchanged.
- **propagation** `lib/widgets/chat/attachment_list.dart` (59) — A plain Text of 'Attachment: ' followed by the raw name is laid out with the Unicode bidi algorithm, so the row reads 'Attachment: invoiceexe.pdf' (the plain Text at line 28 does the same for an unsaved attachment).
- **sink** `lib/widgets/chat/attachment_menu.dart` (67) — View in Folder hands the saved path to explorer.exe /select, open -R or xdg-open, so the desktop file manager shows the same overridden name for the executable on disk.

### Evidence
- `rust/telepathy-core/src/internal/messages.rs` (153) — Attachment { name: String, data: Vec<u8> } carries the peer's name with no validation; send_chat and the controller clone it as is.
- `rust/telepathy-core/src/types.rs` (186) — ChatMessage::attachments() returns (a.name.clone(), a.data.clone()) to Dart; the name is not normalized.
- `lib/core/utils/file_utils_native.dart` (20) — Only [\x00-\x1f] is stripped from the basename; no Unicode formatting character is removed anywhere in lib/ (no bidi handling exists in hand-written Dart).
- `lib/controllers/chat_controller.dart` (125) — Auto-save of every received attachment with the raw peer name; line 131 keys chat.files by the same raw name.
- `lib/widgets/chat/attachment_list.dart` (59) — Plain Text of the raw peer name; the row text is 'Attachment: invoice<U+202E>fdp.exe'.
- `lib/widgets/chat/attachment_menu.dart` (67) — explorer.exe /select,<path>, open -R <path> and xdg-open <parent> reveal the saved file in the OS file manager.
- `test/core/utils/file_utils_native_test.dart` (33) — Existing tests pin that Unicode letters are preserved by design and have no bidi case.
- `lib/core/utils/file_utils_web.dart` (30) — Sibling surface: on web the browser download uses the raw peer name with no sanitizer at all.
- `test/sec_attachment_filename_bidi_test.dart` (96) — Red: 'Expected: false / Actual: <true> / sanitizeFileName kept <U+202A> in invoice<U+202A>fdp.exe' - the first formatting character already survives the sanitizer.
- `test/sec_attachment_filename_bidi_test.dart` (151) — Red through the real receive path: 'Expected: false / Actual: <true> / the attachment was auto-saved as invoice<U+202E>fdp.exe ...; observed: {on_disk_names: [invoice<U+202E>fdp.exe], chat_file_names: [invoice<U+202E>fdp.exe], saved_bytes: PEER}'.
- `test/widgets/chat/sec_attachment_filename_bidi_test.dart` (91) — Red with the real text layout: 'Expected: 'exe' / Actual: 'pdf' / the row reads as "Attachment: invoiceexe.pdf": the extension the user sees is not the one on disk; row text: Attachment: invoice<U+202E>fdp.exe'.

## Mechanism

A contact in an active direct call names a chat attachment, and the app auto-saves every received attachment to Downloads/Telepathy and lists it in the chat before the user does anything. sanitizeFileName reduces the name to a basename but its only character filter is [\x00-\x1f], so the Unicode bidi formatting characters (U+202A-U+202E, U+200E, U+200F, U+061C, U+2066-U+2069) pass through; no other layer between the session decoder and the disk or the chat row removes them. The attachment invoice<U+202E>fdp.exe is therefore written as an executable under that exact name, and the chat row, a plain Flutter Text that applies the Unicode bidi algorithm, lays its glyphs out so the row reads 'Attachment: invoiceexe.pdf'. View in Folder then reveals the same file in the desktop file manager, which applies the same algorithm. Reproduced with three red tests through the real receive path (ChatStateController.messageReceived -> saveToDownloads -> File.writeAsBytes) and the real text layout (MessageItem -> AttachmentList -> Text): the temp Downloads/Telepathy holds invoice<U+202E>fdp.exe with the peer's bytes, chat.files is keyed by the same name, and the row's visually trailing extension is 'pdf' while the real one is 'exe'. The existing tests pin that ordinary Unicode letters survive and have no bidi case.

## Reproduction (fails on current master)

- Tests: `sec_attachment_filename_bidi sec_sanitizeFileName_removes_bidi_formatting_characters`, `sec_attachment_filename_bidi sec_messageReceived_saves_attachment_under_a_name_without_bidi_override`, `sec_attachment_row_shows_the_real_extension_of_a_peer_attachment`
- Files: `test/sec_attachment_filename_bidi_test.dart`, `test/widgets/chat/sec_attachment_filename_bidi_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/sec_attachment_filename_bidi_test.dart test/widgets/chat/sec_attachment_filename_bidi_test.dart
```

- Native interface and input: A saved contact (peer-mallory in the tests) in an active direct call who names a chat attachment invoice<U+202E>fdp.exe; the attachment bytes are the four dummy bytes 'PEER'.

- Payload / fixture: `attachment name invoice\u202Efdp.exe (Dart literal; U+202E is the right-to-left override): reads as invoiceexe.pdf, saved with the real extension .exe`; `attachment name invoice<mark>fdp.exe for each of U+202A, U+202B, U+202C, U+202D, U+202E, U+200E, U+200F, U+061C, U+2066, U+2067, U+2068, U+2069 (sanitizer test)`

Observed result: All three tests fail on the defect (red-run.txt): 'Expected: false / Actual: <true> / sanitizeFileName kept <U+202A> in invoice<U+202A>fdp.exe'; 'Expected: false / Actual: <true> / the attachment was auto-saved as invoice<U+202E>fdp.exe: the file manager will show an extension other than the real one; observed: {on_disk_names: [invoice<U+202E>fdp.exe], chat_file_names: [invoice<U+202E>fdp.exe], saved_bytes: PEER}'; 'Expected: 'exe' / Actual: 'pdf' / the row reads as "Attachment: invoiceexe.pdf": the extension the user sees is not the one on disk; row text: Attachment: invoice<U+202E>fdp.exe'.

## Conditions

- The attacker is a saved contact who is the peer of an active direct call; chat with attachments is accepted only from that peer, whom the design already lets send any attachment.
- The user judges the file by its rendered name and opens it from Downloads/Telepathy (directly or through View in Folder) for the disguised executable to run.
- The desktop file manager (Windows Explorer, macOS Finder) applies the Unicode bidi algorithm to file names, so the saved name shows the overridden extension there as well; that rendering was not observed locally, only the Flutter chat row was.
- The auto-save happens only when the platform Downloads directory is available (getDownloadsDirectory() non-null); the chat row shows the raw name either way.

## Suggested fix

Reject or strip the Unicode bidi formatting characters (U+202A-U+202E, U+2066-U+2069, U+200E, U+200F, U+061C) from a peer-supplied attachment name before it is used anywhere: in sanitizeFileName for the file on disk, and in the chat row so the displayed name is the saved name (sanitizeFileName is @visibleForTesting today, so expose a public helper for the row). Ordinary Unicode letters must keep passing, as test/core/utils/file_utils_native_test.dart pins. The web download path (lib/core/utils/file_utils_web.dart:30) uses the raw name for the browser download and needs the same treatment. Once fixed, the three sec_attachment_filename_bidi tests go green.

Suggested changes:

- `lib/core/utils/file_utils_native.dart`:

```rust
final sanitized = p.basename(normalized).replaceAll(
      // C0 controls and the Unicode bidi formatting characters: embeddings and
      // overrides (U+202A-U+202E), marks (U+061C, U+200E, U+200F) and isolates
      // (U+2066-U+2069) have no use in a file name and change how it reads.
      RegExp(r'[\x00-\x1f\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]'),
      '',
    );
```

- `lib/widgets/chat/attachment_list.dart`:

```rust
// At both render sites (lines 28 and 59): show the name the file was saved
// under, never the raw peer name, so the row cannot display an extension
// the bytes do not have. attachmentDisplayName is a public wrapper around
// the sanitizer's character filter in lib/core/utils/file_utils_native.dart.
Text('Attachment: ' + attachmentDisplayName(attachment.$1))
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
