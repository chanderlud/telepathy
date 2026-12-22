# SEC-005 — Peer attachments are auto-saved to Downloads/Telepathy with no aggregate file-count or byte limit

**Final status (2026-12-22): fixed.** A message carries at most 50 attachments, and a contact can have 200 files and 512 MiB saved while the app runs. Branch: `security-3-content`, `security-5-attachments`. Regression test: `a_received_message_with_too_many_attachments_is_dropped` in `rust/telepathy-core/tests/core_integration_test/chat.rs`, `a contact past the file limit saves nothing more, also in a new call` in `test/controllers/chat_controller_test.dart`, `files still being saved count towards the size limit` in `test/controllers/chat_controller_test.dart`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood medium: The sender must be a saved contact and the victim must be in an accepted direct call, but from then on each attachment is an ordinary valid frame that needs no further victim interaction, and nothing throttles the write path.; impact medium: Unbounded persistent growth of the user's storage and inode usage in a user-visible folder, surviving chat cleanup and profile removal, up to 8 MiB per frame, until the disk is full. Confined to the victim device's storage availability; no confidentiality or integrity effect.) |
| Confidence | high: Source shows no aggregate control anywhere on the path, the only receive-side bound is per frame, and the real Dart receive path was reproduced locally with 51 distinct attachments producing 51 files. |
| Fingerprint | `dart-attachment-autosave-unbounded-cardinality` |
| Review chain | found by GLM 5.4 (h43-flutter) → reproduced by GLM 5.4 (v11) → final check by Kimi k3.1-pro (f143) |
| Coverage units | `lib%2Fcontrollers%2Fchat_controller.dart%23messageReceived%20auto-save :: lib%2Fcontrollers%2Fchat_controller.dart%23auto-save%20to%20Downloads%2FTelepathy` |

## Where the defect is

**Root cause.** ChatStateController.messageReceived (lib/controllers/chat_controller.dart:116-137) hands every attachment of every received ChatMessage to saveToDownloads (lib/core/utils/file_utils_native.dart:39-70), which writes Downloads/Telepathy/<sanitized name> with File.writeAsBytes. No code on the path keeps a per-chat or per-directory count or byte total; the Rust receive loop (call_controller) forwards every Chat frame unconditionally through the FrontendEvents chat forwarder, whose ChatBacklog (rust/telepathy-core/src/internal/frontend_events.rs:218-243) bounds only unanswered deliveries and is released as soon as the void Dart callback returns, and the frame-size admission check (chat_message_fits_frame) exists only on the local send path. _clear() releases in-memory state only and the download directory has no cleanup path, so the aggregate is bounded only by the disk.

**Intended behaviour.** Auto-saving peer attachments must be bounded by an aggregate per-chat (or per-directory) file count and/or byte budget. Once the bound is reached, further attachments must be refused before any write (left in the message for an explicit user save, with a visible notice), so a peer cannot grow the user's Downloads/Telepathy without limit.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/call/controller/mod.rs` (393) — Decodes the peer's ProtocolMessage::Chat inside the active direct call and hands it to FrontendEvents::chat (lines 394-399); the select loop then reads the next frame. The call's ChatBacklog bounds only unanswered frontend deliveries (overflow arm at lines 367-374), not what the frontend does with a delivered message.
- **propagation** `rust/telepathy-core/src/internal/frontend_events.rs` (153) — Charges the message (text plus each attachment's name and data length, lines 218-228) against the call backlog and queues Observation::Chat for the detached dispatcher, which invokes the callback; the charge is returned when the frontend answers (ChatCharge drop, lines 253-257). Names and bytes pass through unchanged.
- **propagation** `rust/telepathy-core/src/flutter/callbacks.rs` (55) — Forwards the ChatMessage across the Flutter Rust bridge to the Dart callback.
- **propagation** `lib/main.dart` (257) — Wires chatStateController.messageReceived as the messageReceived callback.
- **propagation** `lib/controllers/chat_controller.dart` (116) — Receives the peer's ChatMessage and begins handling its attachments. Declared void and async, so the bridge delivery is answered when the function returns at its first await (line 122 or 125), while the attachment loop below keeps running.
- **propagation** `lib/controllers/chat_controller.dart` (120) — Iterates every attachment of the message with no aggregate count or cumulative-byte check.
- **propagation** `lib/controllers/chat_controller.dart` (125) — Awaits saveToDownloads for each attachment.
- **sink** `lib/core/utils/file_utils_native.dart` (60) — File.writeAsBytes persists the peer bytes as Downloads/Telepathy/<sanitized name>, creating a new file for every distinct name, with no quota and no cleanup path.

### Evidence
- `rust/telepathy-core/src/internal.rs` (80) — SESSION_MAX_FRAME_LENGTH = 8 MiB is the only bound on what one frame may carry and applies to each individual frame, not to the aggregate a peer may send.
- `rust/telepathy-core/src/internal/call/chat.rs` (22) — The frame-size admission check (chat_message_fits_frame) runs only in send_chat on the local outgoing path; the receive side has no equivalent admission control.
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (393) — Every Chat frame is forwarded to FrontendEvents::chat unconditionally and the loop continues reading the next frame.
- `rust/telepathy-core/src/internal/frontend_events.rs` (228) — The only receive-side aggregate control, added by PR #140: more than MAX_UNANSWERED_CHAT_MESSAGES (100, line 30) or MAX_UNANSWERED_CHAT_BYTES (4 x 8 MiB, line 33) of unanswered deliveries cancels the backlog token and the call ends as FrontendUnresponsive. A charge is returned as soon as the frontend answers (ChatCharge drop, lines 253-257), which for the void Dart callback is immediate, so a frontend that keeps up never trips it.
- `lib/controllers/chat_controller.dart` (116) — void messageReceived(ChatMessage message) async: the bridge delivery is answered when this function returns at its first await, before any attachment has been written.
- `lib/controllers/chat_controller.dart` (120) — The attachment loop has no counter or byte accounting.
- `lib/controllers/chat_controller.dart` (125) — Every attachment is passed to saveToDownloads.
- `lib/controllers/chat_controller.dart` (262) — _clear (lines 262-268) releases only in-memory messages, attachments and file records; saved downloads are untouched.
- `lib/core/utils/file_utils_native.dart` (39) — saveToDownloads has destination lookup and per-write error handling only; no quota or admission limit.
- `lib/core/utils/file_utils_native.dart` (60) — writeAsBytes creates or overwrites Downloads/Telepathy/<name>; distinct names yield distinct files.
- `PRIVACY.md` (19) — Received attachments are saved to the Downloads location and remain there until deleted.
- `PRIVACY.md` (43) — Profile removal does not delete downloaded attachments.
- `test/sec_attachment_autosave_cardinality_test.dart` (130) — Fail-first test: after 51 one-byte attachments with distinct names were delivered through messageReceived with getDownloadsDirectory redirected to a temp directory, the assertion expects at most 50 files; the run at HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca observed 51 including saved-50.txt.

## Mechanism

During an active direct call, a contact's ChatMessage frames are delivered to ChatStateController.messageReceived, which hands every attachment to saveToDownloads; each attachment with a distinct sanitized name becomes a new persistent file in Downloads/Telepathy. Neither the receive loop nor the write site tracks a per-chat or per-directory file count or byte total, so the only bound is the 8 MiB session frame limit applied to each individual frame. A contact can therefore grow the local user's storage and inode usage without limit during a call, and the files survive chat cleanup and profile removal (PRIVACY.md documents that they remain until manually deleted). PR #140 added a per-call ChatBacklog on the Rust receive path that ends a call as FrontendUnresponsive once more than 100 chat messages or 4 x 8 MiB of chat bytes are unanswered (rust/telepathy-core/src/internal/frontend_events.rs:30,33,228; call/controller/mod.rs:367-374); that bound covers deliveries the frontend has not answered, and the Dart callback is void messageReceived(...) async (lib/controllers/chat_controller.dart:116), answered as soon as it returns at its first await, so it does not bound the auto-save. Reproduced again at HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca: 51 one-byte attachments left 51 files.

## Reproduction (fails on current master)

- Test: `sec_attachment_autosave_aggregate_cardinality_is_bounded`
- Files: `test/sec_attachment_autosave_cardinality_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/sec_attachment_autosave_cardinality_test.dart
```

- Native interface and input: A saved contact on an active direct call with the victim sends ChatMessage frames carrying attachments; the victim's app writes each one to Downloads/Telepathy without asking.

- Payload / fixture: `51 ChatMessage frames, each carrying one 1-byte attachment named saved-00.txt through saved-50.txt (the byte is the index)`

Observed result: Expected: a value less than or equal to <50> / Actual: <51> / Which: is not a value less than or equal to <50> / Downloads/Telepathy must hold at most 50 peer attachments; it holds 51: [saved-00.txt, ..., saved-50.txt] (test/sec_attachment_autosave_cardinality_test.dart:130). Rerun at HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca: 1 failed, 0 passed.

## Conditions

- The sender must be a saved contact in an active direct call: Rust reads Chat only inside a live call slot and closes unknown peers after admission.
- The victim must have accepted (or already be in) a direct call with the contact; no further interaction is needed for each attachment to be saved.
- Attachments need distinct sanitized names so that writes do not overwrite earlier files; each frame must fit the 8 MiB session frame limit.

## Suggested fix

Give auto-saving an aggregate budget. In ChatStateController.messageReceived, track the number (and optionally total bytes) of peer attachments saved during the chat and stop calling saveToDownloads once a constant bound is reached, leaving further attachments in the message for an explicit user save and surfacing a notice; reset the budget in _clear when the chat moves to a new call. The ChatBacklog that PR #140 added on the Rust side bounds unanswered deliveries, not saved files, so it is not a substitute. Enforce the same bound at the write site in saveToDownloads by counting existing entries in Downloads/Telepathy before creating a new one, so the limit also holds across restarts. When landing the fix, consider adding path_provider_platform_interface to dev_dependencies (as shared_preferences_platform_interface already is) so the test's ignore of depend_on_referenced_packages can be dropped.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
