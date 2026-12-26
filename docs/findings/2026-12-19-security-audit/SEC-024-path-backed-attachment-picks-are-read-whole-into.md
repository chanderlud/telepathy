# SEC-024 — Path-backed attachment picks are read whole into memory and retained with no size limit

**Final status (2026-12-22): fixed.** A picked file uses the same bounded read. Branch: `security-6-local-input`. Regression test: `a file one byte over it is refused, and one that fills it is kept` in `test/widgets/chat/chat_pick_race_test.dart`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood low: Needs the local user to choose an over-50 MiB file in the attach picker during a call. A remote peer cannot trigger it (peer attachments are capped by the 8 MiB session frame), so an attacker must deliver the file by another channel and persuade the user. The accidental case, a user attaching a large video, is common but self-inflicted.; impact low: The file is buffered whole in a background isolate and again in the composer with no bound, so a large enough pick can exhaust the Telepathy process's memory and hang or crash it, and the bytes stay in the composer after a send is rejected. Confined to the user's own client and cleared by a restart or the call ending. Not measured here: the demonstration stops at retention of 50 MiB + 1 byte.) |
| Confidence | high: The missing check is unambiguous in source (the 50 MiB check sits inside the mobile path-null branch, which returns before the path-backed branch) and the red test reproduces the retention through the real controller path with a real on-disk file; the only substituted component is the platform picker dialog. |
| Fingerprint | `flutter-chat-file-picker-unbounded-attachment-read` |
| Review chain | found by GLM 5.4 (h43-flutter) → reproduced by GLM 5.4 (v42) → final check by Kimi k3.1-pro (f143) |
| Coverage units | `lib%2Fcontrollers%2Fchat_input_controller.dart%23file%20picker%20and%20clipboard%20attachment%20ingestion :: local%20file%20and%20clipboard%20bytes%20to%20retained%20outgoing%20ChatMessage%20attachments` |

## Where the defect is

**Root cause.** ChatInputController.chooseFile applies its 50 MiB check only inside the Android/iOS branch for a pick with no path (lib/controllers/chat_input_controller.dart:75-118), using filePickerFile.length() (line 78) before readAsBytes() (line 113). Every pick that reports a path, on any platform, falls through that branch's return to File(path) and ChatStateController.addAttachmentFile (lines 136-138), which calls compute(_readFileBytes, file.path) (lib/controllers/chat_controller.dart:181), an unbounded File.readAsBytes() (lines 9-12), and appends the result to the composer (line 199) without consulting the picker-reported size. The only later size decision is the 8 MiB session frame check in send_chat (rust/telepathy-core/src/internal/call/chat.rs:22), which runs after the bytes are already buffered and retained.

**Intended behaviour.** A path-backed pick larger than the per-file limit the composer already declares (50 MiB) is rejected before its bytes are read into memory, with the same 'File too large' report the pathless mobile branch shows, and nothing from it remains in the composer.

### Trace
- **entrypoint** `lib/controllers/chat_input_controller.dart` (61) — The attach-file action's pick: FilePicker.pickFile() returns a PlatformFile whose name, path and size are whatever the user chose from disk, so its contents are untrusted local data.
- **propagation** `lib/controllers/chat_input_controller.dart` (136) — Any pick that reports a path (every desktop pick, and a mobile pick with a path) reaches File(path) and addAttachmentFile (lines 136-138) without the 50 MiB check, which lives only in the Android/iOS path-null branch above and returns there.
- **propagation** `lib/controllers/chat_controller.dart` (181) — compute(_readFileBytes, file.path) runs File(path).readAsBytes() in a background isolate, buffering the whole file into one Uint8List before anything has looked at its length.
- **sink** `lib/controllers/chat_controller.dart` (199) — The unbounded byte list is appended to the outgoing composer attachments and kept until the call ends, the user removes it or a send succeeds. _addFile also records the File and, for images, an Image.memory backed by those bytes; the only later size decision is the 8 MiB frame check in send_chat.

### Evidence
- `lib/controllers/chat_input_controller.dart` (98) — The 50 MiB limit (maxFileSize) is declared inside the Android/iOS branch for a pick with path == null and is checked against filePickerFile.length() (line 99) before readAsBytes() (line 113).
- `lib/controllers/chat_input_controller.dart` (118) — The mobile block closes here after its own return at line 116; every pick that continues to the path-based branch has had no size check.
- `lib/controllers/chat_controller.dart` (11) — _readFileBytes is File(path).readAsBytes(): a whole-file read with no bound.
- `lib/controllers/chat_controller.dart` (199) — attachments.add((newName, bytes)) with no per-file size condition; _addFile on the next line also keeps the File and, for image attachments, stores an Image.memory backed by those bytes in the files map. Non-image files entries store (file, null).
- `lib/widgets/chat/chat_widget.dart` (83) — On send the retained list is copied into telepathy.buildChat (line 87). Read from source; not exercised.
- `rust/telepathy-core/src/internal.rs` (560) — build_chat collects every supplied name and byte vector into ChatMessage.attachments with no size decision.
- `rust/telepathy-core/src/internal/call/chat.rs` (22) — The strongest downstream control: send_chat rejects an encoded chat over SESSION_MAX_FRAME_LENGTH (8 MiB) with AttachmentsTooLarge, but only when the user sends, after Dart has buffered and retained the bytes.
- `test/sec_chat_file_picker_unbounded_attachment_read_test.dart` (149) — Red assertion: the composer keeps no attachment after an over-limit path-backed pick. It fails on the current code with Actual: [52428801], again at HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca.

## Mechanism

Telepathy's composer enforces a 50 MiB per-file limit only for Android/iOS picks that report no path. A pick that reports a path (every desktop pick, and any mobile pick with a path) goes straight to ChatStateController.addAttachmentFile, which reads the whole file with File.readAsBytes in a background isolate and keeps the bytes in the outgoing attachments with no size check. The 8 MiB session frame check in send_chat rejects the send only afterwards, so the full contents are buffered and retained first. Reproduced with a 52,428,801-byte (50 MiB + 1) dummy file through the real picker-to-composer path: the composer retained every byte. Reaching the path needs the local user to choose the file during a call; no crash was measured and the effect is confined to the user's own client.

## Reproduction (fails on current master)

- Tests: `sec_path-backed pick over the 50 MiB limit is rejected before composer retention`, `sec_path-backed pick within the limit is kept in the composer (control)`
- Files: `test/sec_chat_file_picker_unbounded_attachment_read_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/sec_chat_file_picker_unbounded_attachment_read_test.dart
```

- Native interface and input: The least-privileged principal is whoever controls the contents of a file the user picks: a download, a shared drive, another program, or an attacker who persuades the user to attach their file during a call. No remote Telepathy peer can reach this path without that user action.

- Payload / fixture: `oversize.pdf: a zero-filled file of exactly 52,428,801 bytes (50 MiB + 1 byte), written to a test temp directory and reported by the picker fixture with its real path and real size.`

Observed result: The red test fails on the current code: 'Expected: empty / Actual: [52428801] / a path-backed pick larger than the 50 MiB limit must be rejected before it is retained in the composer' (test/sec_chat_file_picker_unbounded_attachment_read_test.dart:149). The composer retained the entire 52,428,801-byte file. The control test passed with [9]. Rerun at HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca: 1 failed, 1 passed.

## Conditions

- The user opens the attach-file picker during a direct call (the composer accepts attachments only while a direct call is active) and chooses a file larger than 50 MiB.
- Any build where the picker reports a path: every desktop pick and any mobile pick that reports one. The web build is unaffected because it has no path and reports 'Failed to load file'.
- A file over 50 MiB exists on the user's disk and is the one chosen. A remote Telepathy peer cannot create it: peer attachments are bounded by the 8 MiB session frame.

## Suggested fix

Check a pick's size before any path-backed read, on every platform, against the same 50 MiB limit the pathless mobile branch already uses. In ChatInputController.chooseFile (lib/controllers/chat_input_controller.dart, after the path == null guard at lines 122-134 and before File(path) at line 136), take the picker-reported length (filePickerFile.length(), which native pickers provide without reading) with File(path).length() as the fallback, show the existing 'File too large' dialog and return when it is over the limit. Replace the branch-local maxFileSize with one shared constant, maxAttachmentBytes in lib/controllers/chat_controller.dart, which chat_input_controller.dart already imports. As a second layer so every caller is covered, have ChatStateController.addAttachmentFile (lib/controllers/chat_controller.dart, before the read at line 181) refuse a File whose length() is over the limit before calling compute(_readFileBytes, ...). Consider tightening the limit toward the 8 MiB session frame budget so the composer never retains bytes a send will reject. After the change test/sec_chat_file_picker_unbounded_attachment_read_test.dart must pass and its control test must still keep a 9-byte pick.

Suggested changes:

- `lib/controllers/chat_input_controller.dart`:

```rust
// In chooseFile, after the path == null guard (lines 122-134), before File(path) at line 136:
      // Every pick with a path is read whole into memory, so its size is
      // checked before the read on every platform. Native pickers report the
      // size without reading; fall back to the file system.
      final int length =
          await filePickerFile.length() ?? await File(path).length();
      if (_callEnded(generation)) return;
      if (length > maxAttachmentBytes) {
        final navigatorState = navigatorKey.currentState;
        if (navigatorState != null && navigatorState.mounted) {
          final context = navigatorState.context;
          if (!context.mounted) return;
          showErrorDialog(
            context,
            'File too large',
            'The selected file exceeds the maximum size limit of 50MB.',
          );
        }
        return;
      }

      final file = File(path);
      await chatStateController.addAttachmentFile(name, file,
          generation: generation);

// The pathless mobile branch (lines 97-111) keeps its check but uses the
// shared constant instead of its local maxFileSize.
```

- `lib/controllers/chat_controller.dart`:

```rust
// Top level: the largest attachment the composer accepts, in bytes.
const int maxAttachmentBytes = 50 * 1024 * 1024;

// In addAttachmentFile, before bytes = await compute(_readFileBytes, file.path):
    // The file is read whole into memory. One that is too large is refused
    // before the read starts, whatever the caller checked.
    if (await file.length() > maxAttachmentBytes) {
      if (!active || generation != _callGeneration) return;
      if (navigatorKey.currentState != null &&
          navigatorKey.currentState!.mounted) {
        showErrorDialog(
          navigatorKey.currentState!.context,
          'File too large',
          'The selected file exceeds the maximum size limit of 50MB.',
        );
      }
      return;
    }
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
