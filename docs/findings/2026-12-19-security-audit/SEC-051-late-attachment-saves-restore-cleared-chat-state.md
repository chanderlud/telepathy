# SEC-051 — Late attachment saves restore cleared chat state in another contact's call

**Final status (2026-12-22): fixed.** A late save completes a record nobody shows. Branch: `security-5-attachments`. Regression test: `a save that finishes after its call stays out of the next call` in `test/controllers/chat_controller_test.dart`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood medium: An admitted contact can send Chat immediately before Goodbye, and the ordered frontend dispatcher produces the receive-then-end sequence whenever the asynchronous save is still pending.; impact low: The demonstrated effect is that a previous contact's attachment entry, its File and its Image.memory bytes are retained on the chat after the save outlasts the call, and are still present during the next contact's active call. files is a lookup for rendering message attachments, the cleared conversation holds no message that names the entry, and what is sent comes from the separate attachments list. No remote read, cross-contact disclosure, code execution, or additional file-write capability was demonstrated.) |
| Confidence | high: The missing guard is unambiguous in source and differs from every sibling writer, no other path clears files, and a deterministic offline test through the real receive path and a real file write shows teardown clearing files and advancing the generation, then the late _addFile leaving ada.png in files during the next contact's active call; the companion test confirms teardown clears an entry recorded before the call ended. |
| Fingerprint | `lib/controllers/chat_controller.dart:messageReceived:attachment-entries-added-after-call-end` |
| Review chain | found by GLM 5.4 (h43-flutter) → reproduced by Kimi k3.1-pro (v69) → final check by GLM 5.4 (f161) |
| Coverage units | `lib%2Fcontrollers%2Fchat_controller.dart%23messageReceived%20auto-save :: lib%2Fcontrollers%2Fchat_controller.dart%23auto-save%20to%20Downloads%2FTelepathy` |

## Where the defect is

**Root cause.** messageReceived does not capture _callGeneration before its attachment loop, and after either the native or the web saveToDownloads await it calls _addFile without re-checking active and that generation. The sibling writers addAttachmentFile and addAttachmentMemory, and the send path, perform this lifecycle check; the receive path does not, so a completion that outlasts its call repopulates files, _imageKeys and the image preview after teardown has cleared them.

**Intended behaviour.** A received attachment belongs only to the call that delivered it. Its disk save may finish in Downloads/Telepathy, but a completion after call end or a call-generation change must not repopulate files, image state, or any other current-conversation state.

### Trace
- **entrypoint** `lib/controllers/chat_controller.dart` (116) — The Flutter callback for a peer Chat message adds the message and begins iterating its peer-supplied attachments without capturing callGeneration.
- **propagation** `lib/core/utils/file_utils_native.dart` (60) — The native implementation (selected by the conditional export in file_utils.dart under dart.library.io) awaits the attachment write, so later Dart events run before the receive path records the file.
- **propagation** `lib/controllers/state_controller.dart` (410) — On the production path, CallEnded clears the active contact, sets the lifecycle to idle and notifies listeners; ChatStateController._adoptCall(null) then runs _clear and increments callGeneration because the prior contact id is non-null.
- **sink** `lib/controllers/chat_controller.dart` (131) — After the save completes, _addFile runs without an active or generation check and stores the File and Image.memory preview in files; the next call adopted from idle does not clear it because _adoptCall only clears on a contact-to-different-contact transition.

### Evidence
- `lib/controllers/chat_controller.dart` (88) — The controller contract says the conversation, draft and attachments of a call are dropped when it ends or gives way to another call, and nothing written for one contact can reach another.
- `lib/controllers/chat_controller.dart` (106) — _adoptCall calls _clear only when the prior contact id is non-null and differs, so an idle-to-contact adoption does not remove an entry restored after teardown.
- `lib/controllers/chat_controller.dart` (125) — The native receive path awaits saveToDownloads without first capturing callGeneration.
- `lib/controllers/chat_controller.dart` (131) — _addFile is called after the await with no active or generation validation; the web branch has the same pattern at lines 122-123.
- `lib/controllers/chat_controller.dart` (164) — addAttachmentFile supplies the missing sibling control by returning when the chat is inactive or the generation is stale, re-checked after its read at lines 185 and 197; addAttachmentMemory does the same at line 213.
- `lib/controllers/chat_controller.dart` (243) — An image-named attachment stores its File and Image.memory preview in files; _imageKeys separately retains the name at line 246.
- `lib/controllers/chat_controller.dart` (257) — clearState is the only other caller of _clear and has no callers under lib/, so nothing clears files when a call is adopted from idle.
- `lib/controllers/state_controller.dart` (26) — StateController starts with _callLifecycle idle.
- `lib/controllers/state_controller.dart` (99) — setActiveContact returns without adopting a non-null contact while the lifecycle is idle; endOfCall sets idle at line 433. A direct call is adopted only after setPendingContact sets connecting at line 123, which is the sequence every other chat test uses.
- `rust/telepathy-core/src/internal/frontend_events.rs` (317) — The shared dispatcher polls each delivery once before taking the next observation, so invocations happen in emission order without waiting for an earlier frontend callback to finish, permitting Chat then CallEnded processing during the save.
- `lib/main.dart` (224) — The CallEnded callback reaches StateController.endOfCall.
- `test/controllers/sec_chat_attachment_call_end_test.dart` (156) — setUp calls setPendingContact(_ada) before setActiveContact(_ada), so the lifecycle is connecting when Ada is adopted and her direct call is active for the chat.
- `test/controllers/sec_chat_attachment_call_end_test.dart` (33) — The fake PathProviderPlatform holds getDownloadsPath on downloadsPathAvailable, so the attachment save stays pending until the test releases it.
- `test/controllers/sec_chat_attachment_call_end_test.dart` (194) — The race test asserts Ada is the active contact and chat.active is true before the receive, so the endOfCall that follows has a real call to clear.
- `test/controllers/sec_chat_attachment_call_end_test.dart` (197) — The test invokes the real receive method and calls endOfCall synchronously at line 198 while the save is still gated.
- `test/controllers/sec_chat_attachment_call_end_test.dart` (200) — Lines 199-201 assert the chat is inactive, callGeneration advanced and files is empty, so teardown cleared the conversation before the save completed.
- `test/controllers/sec_chat_attachment_call_end_test.dart` (206) — After releasing the gate and awaiting processing, the test verifies the real file write under the TMPDIR scratch before the security assertion.
- `test/controllers/sec_chat_attachment_call_end_test.dart` (212) — Grace's call is adopted with setPendingContact then setActiveContact, and lines 213-214 confirm her call is active, so the final assertion runs during a different contact's call.
- `test/controllers/sec_chat_attachment_call_end_test.dart` (216) — The assertion that files is empty fails with ada.png present, demonstrating that the late _addFile landed on the idle chat and survived into Grace's call.
- `test/controllers/sec_chat_attachment_call_end_test.dart` (183) — The companion test completes the save during the call, confirms the entry is present, then calls endOfCall; this assertion that files is empty passes, showing teardown clears an entry recorded before the call ended.

## Mechanism

ChatStateController.messageReceived adds a received message synchronously but records each attachment only after awaiting saveToDownloads, with no check that the chat is still active or that callGeneration is unchanged. When CallEnded is delivered while that save is pending, StateController.endOfCall notifies the chat and _adoptCall(null) clears the conversation, files and image keys and advances callGeneration; the later completion then calls _addFile and restores the entry on the idle chat. Because _clear runs only on a contact-to-different-contact transition and clearState has no callers, the restored entry, including its File and Image.memory preview, is still in files when the next call is adopted from idle. This violates the controller's per-contact lifecycle contract. The committed regression test reproduces the whole sequence through the real receive path and a real file write: it activates Ada's call, invokes messageReceived, calls endOfCall while the save is gated, asserts that teardown emptied files and advanced the generation, releases the save and confirms the write landed, adopts Grace's call and asserts her call is active, then asserts files is empty; that final assertion fails with ada.png present in Grace's call. The companion test lets the save finish during the call and confirms that teardown then clears the entry.

## Reproduction (fails on current master)

- Tests: `sec_received_attachment_is_cleared_after_completed_save`, `sec_received_attachment_save_does_not_survive_call_end`
- Files: `test/controllers/sec_chat_attachment_call_end_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/controllers/sec_chat_attachment_call_end_test.dart
```

- Native interface and input: A remote saved contact in a direct call sends an attachment immediately before the call ends, causing its receive-side save to finish after the local conversation was cleared.

- Payload / fixture: `A dummy ChatMessage from Ada with one attachment named ada.png containing a small valid 1x1 PNG.`

Observed result: Rerun red. sec_received_attachment_is_cleared_after_completed_save passed; sec_received_attachment_save_does_not_survive_call_end failed at test/controllers/sec_chat_attachment_call_end_test.dart:216 with `Expected: empty`, an Actual files map containing `'ada.png': (_File, Image)` with the real path under the TMPDIR scratch and an `Image(image: ResizeImage(), ...)`, and `Ada's late attachment save must not enter Grace's call`. Every earlier assertion passed, so the entry was recorded after teardown had cleared files and was present while Grace's call was active. With the remediation applied both tests pass.

## Conditions

- The attacker is an admitted contact able to send Chat in an active direct call.
- The Chat message contains at least one attachment; an image extension also retains an Image.memory preview.
- On the production path, CallEnded must be dispatched after messageReceived adds the message but before the awaited attachment save completes; the ordered frontend dispatcher makes this the normal sequence whenever the save is still pending.
- The demonstrated native case requires a working downloads directory and a successful asynchronous file write.

## Suggested fix

Capture _callGeneration on entry to messageReceived. After every saveToDownloads await in both web and native branches, skip _addFile unless the controller is still active and the captured generation equals _callGeneration, matching addAttachmentFile and addAttachmentMemory. Preserve attachment cleanup and the final notification. With this guard the race test goes green: its teardown advances the generation and leaves the chat inactive, so the late save is dropped and Grace's call starts with files empty; the companion test is unaffected because its save completes while the call and its generation are unchanged.

Suggested change:

- `lib/controllers/chat_controller.dart`:

```rust
  /// called when a new chat message is received by the backend
  void messageReceived(ChatMessage message) async {
    // The save can outlast the call that delivered the message.
    final int generation = _callGeneration;
    messages.add(message);

    // handle any attachments
    for (var attachment in message.attachments()) {
      if (kIsWeb) {
        await saveToDownloads(attachment.$2, attachment.$1);
        if (!active || generation != _callGeneration) continue;
        _addFile(attachment.$1, null, attachment.$2);
      } else {
        File? file = await saveToDownloads(attachment.$2, attachment.$1);
        if (file == null) {
          continue;
        }

        // A save that finished after its call ended belongs to no call.
        if (!active || generation != _callGeneration) continue;

        // add the file record
        _addFile(attachment.$1, file, attachment.$2);
      }
    }

    // remove attachment data from memory
    message.clearAttachments();
    notifyListeners();
  }
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
