# SEC-036 — NTFS stream syntax survives attachment filename sanitization

**Final status (2026-12-22): fixed.** A colon in a received name is replaced before saving. What Windows did with the old name was never observed, and the fix does not depend on it. A name that is only a separator becomes "attachment". Branch: `security-5-attachments`. Regression test: `characters Windows forbids are replaced` in `test/core/utils/file_name_test.dart`, `a name with nothing left becomes "attachment"` in `test/core/utils/file_name_test.dart`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: needs validation** — a fact outside this repository decides it. No severity is assigned.

| | |
|---|---|
| Confidence | - |
| Fingerprint | `flutter-attachment-ntfs-stream-name` |
| Review chain | found by GLM 5.4 (h44-flutter-utils) → reproduced by GLM 5.4 (v46) → final check by Kimi k3.1-pro (f147) |
| Coverage units | `lib%2Fcore%2Futils%2Ffile_utils_native.dart%23sanitizeFileName%20character%20set :: lib%2Fcore%2Futils%2Ffile_utils_native.dart%23sanitizeFileName` |

## The lead

An admitted contact in an active direct call can name an attachment existing.txt::$DATA or existing.txt:audit. Rust hands the name to Dart unchanged (Attachment carries any UTF-8 name; the only bound is the 8 MiB session frame), ChatStateController.messageReceived saves every received attachment automatically, and sanitizeFileName keeps ':' because it only reduces separators to a basename, strips U+0000-U+001F, and rejects empty, '.' and '..' names. saveToDownloads then joins that string under <Downloads>/Telepathy and calls File.writeAsBytes (FileMode.write: create or truncate). package:path 1.9.1 passes ':' through basename and join in both its posix and windows styles (Windows rootLength recognises only a leading X:/, separator or UNC), so the stream syntax reaches the final path component on every platform. The committed red test (1c969395) observed this on Linux: sanitizeFileName returned both inputs unchanged and saveToDownloads wrote <temp>/Telepathy/existing.txt::$DATA and <temp>/Telepathy/existing.txt:audit as separate files listed in the directory while the pre-existing existing.txt still read 'original'. That is the intended containment on Linux, macOS, Android and iOS, where ':' is an ordinary filename character; only Windows/NTFS interprets it as a stream selector, and that interpretation was not observed here. If Windows selects the stream, the ::$DATA form replaces the bytes of a pre-existing Downloads/Telepathy file, which a peer can already do by sending an attachment with that plain name because writeAsBytes truncates, and the named-stream form stores peer bytes in a hidden alternate data stream that Explorer and dir do not show, beside a zero-byte base file. The basename reduction still confines the base file to Downloads/Telepathy; nothing outside that directory is claimed, and the app never opens or executes the saved bytes itself (Copy puts a file URI on the clipboard, View in Folder runs explorer.exe /select with an argument list). Re-verified at 932bdfc3 (master e6b42c33 merged): lib/core/utils/file_utils_native.dart, lib/controllers/chat_controller.dart and the red test are unchanged, and the three sec_ tests still fail identically on Linux (saved_path <temp>/Telepathy/existing.txt::$DATA with base_content_after_save 'original' and directory_listing [existing.txt, existing.txt::$DATA]; the named-stream form saved as [existing.txt:audit]). The Windows/NTFS observation remains the decisive missing fact: docs/findings/2026-12-19-security-audit/HANDOFF-windows-ntfs-stream.md assigns it to a Windows workstation and the repository holds no result file.

**Claimed root cause.** sanitizeFileName (lib/core/utils/file_utils_native.dart:15-27) treats basename reduction plus C0-control removal as sufficient for every native platform and never rejects or replaces ':'. saveToDownloads (line 58) uses that peer-controlled string as the final native path component for File.writeAsBytes (line 60), so NTFS stream syntax (name:stream, name::$DATA) reaches Windows path resolution intact.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/call/controller/mod.rs` (393) — The ProtocolMessage::Chat { text, attachments } arm of the active direct-call controller (line 393) hands the peer's decoded attachments, names unchanged, in a ChatMessage to FrontendEvents::chat at line 394 (frontend_events.rs line 153), which charges the call's ChatBacklog and emits the observation delivered to callbacks.message_received.
- **propagation** `rust/telepathy-core/src/types.rs` (186) — The Flutter-facing accessor clones each Attachment.name and data verbatim (line 189) into the tuple delivered to Dart.
- **propagation** `lib/controllers/chat_controller.dart` (125) — Every native received attachment is saved automatically with saveToDownloads(attachment.$2, attachment.$1): the peer's bytes under the peer's original name, with no rename or confirmation.
- **propagation** `lib/core/utils/file_utils_native.dart` (18) — Backslashes become slashes and p.basename drops directory components, but the RegExp at line 20 removes only U+0000-U+001F, line 22 rejects only empty, '.' and '..' results, and line 26 returns every other name, so ':' survives.
- **sink** `lib/core/utils/file_utils_native.dart` (58) — p.join(subdirectory.path, sanitizeFileName(fileName)) uses the peer-controlled string as the final path component and line 60 File.writeAsBytes (FileMode.write: create or truncate) writes the peer's bytes there without rejecting stream syntax or checking that the target is a distinct regular file.

### Evidence
- `rust/telepathy-core/src/internal/messages.rs` (153) — Attachment { name: String, data: Vec<u8> } (lines 153-156) carries any UTF-8 name; the Rust side applies no character validation, only the session-frame bound (chat_message_fits_frame in call/chat.rs).
- `rust/telepathy-core/src/types.rs` (189) — Attachment names cross the Rust-to-Dart interface unchanged: .map(|a| (a.name.clone(), a.data.clone())).
- `lib/controllers/chat_controller.dart` (125) — Received peer attachments are saved automatically under their supplied names; no user rename or confirmation intervenes.
- `lib/core/utils/file_utils_native.dart` (20) — The strongest source-visible character control removes only C0 controls, so ':' is preserved.
- `lib/core/utils/file_utils_native.dart` (22) — Only an empty, '.' or '..' result falls back to a generated name.
- `lib/core/utils/file_utils_native.dart` (60) — File.writeAsBytes with the default FileMode.write creates or truncates whatever the preserved name selects.
- `lib/widgets/chat/attachment_menu.dart` (67) — Post-save uses of the File are a clipboard file URI and explorer.exe /select with an argument list; the app never opens or executes the saved bytes, which bounds the impact to what is written.
- `test/core/utils/file_utils_native_test.dart` (28) — Existing sanitizer tests cover separators, traversal, C0 controls and ordinary Unicode; none exercises ':' or a Windows stream form.
- `test/sec_attachment_ntfs_stream_name_test.dart` (67) — Red at 932bdfc3 (unchanged since 1c969395): Expected: not contains ':'  Actual: 'existing.txt::$DATA' (and 'existing.txt:audit').
- `test/sec_attachment_ntfs_stream_name_test.dart` (91) — Red at 932bdfc3: through the real saveToDownloads with only the path_provider platform interface replaced by a temporary Downloads directory, the saved basename kept ':'; observed saved_path <temp>/Telepathy/existing.txt::$DATA, base_content_after_save original, directory_listing [existing.txt, existing.txt::$DATA] on Linux.
- `test/sec_attachment_ntfs_stream_name_test.dart` (111) — Red at 932bdfc3: the named-stream form was saved as a separate file listed in the directory on Linux (directory_listing [existing.txt:audit], stream_content hidden).
- `rust/telepathy-core/src/internal/frontend_events.rs` (153) — FrontendEvents::chat charges the ChatBacklog and sends Observation::Chat with the ChatMessage; attachment names are not touched on this path (added by PR #140, which shifted the controller arm from line 363 to 393).

## What blocks it

- Windows/NTFS stream selection is unobserved. This workspace is Linux (Flutter 3.50.1, ext4 temporary directory), where ':' is an ordinary filename character: the red test shows the preserved stream syntax becoming a separate regular file and the pre-existing file untouched. Whether dart:io File.writeAsBytes on Windows selects the stream, and whether the ::$DATA form then replaces the base file's bytes, decides whether any boundary is crossed; the hunter's first blocker (no local execution) is resolved by commit 1c969395, and docs/findings/2026-12-19-security-audit/HANDOFF-windows-ntfs-stream.md now assigns that Windows run to a workstation agent with no result recorded in the repository.
- The owner's Downloads volume must be NTFS for stream semantics to exist (ReFS, exFAT and FAT have no alternate data streams); that deployment fact is not observable from the repository.

## How to settle it

Bounded local check: Done again in the worktree at 932bdfc3 (Linux, offline, after one flutter pub get --offline): flutter test --no-pub test/sec_attachment_ntfs_stream_name_test.dart, output $AUDIT_RUN/agents/v58/scratch/SEC-036-run.txt. All three sec_ tests fail because sanitizeFileName and the saved basename keep ':'; the observed: lines record the Linux sink state (separate listed files, base file 'original'). This proves the sanitizer and the path construction and cannot show stream selection, so no further Linux run is decisive.

Owner-observed check (no audit traffic is sent to any deployment): On a Windows build workstation whose Downloads folder is on NTFS (fsutil fsinfo volumeinfo C: reports 'File System Name : NTFS'), check out the worktree branch at commit 1c969395 and run flutter test --no-pub test/sec_attachment_ntfs_stream_name_test.dart. The test uses no network and writes only to a temporary directory it deletes in tearDown. Read the observed: line of each failure: in sec_saveToDownloads_keeps_the_file_a_default_stream_would_replace, base_content_after_save 'replacement' means the peer's bytes replaced the pre-existing file through its default stream; in sec_saveToDownloads_keeps_a_named_stream_an_ordinary_file, stream_content 'hidden' while the saved basename is absent from directory_listing means the bytes went into a hidden alternate data stream. Either result confirms the candidate as a low-severity finding (the base directory is still Downloads/Telepathy, and a peer can already replace a same-named file by its plain name). saved_path null with base_content_after_save 'original', or a listed basename without ':', means Windows treated the colon as an ordinary character or rejected the path, and the candidate is rejected.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
