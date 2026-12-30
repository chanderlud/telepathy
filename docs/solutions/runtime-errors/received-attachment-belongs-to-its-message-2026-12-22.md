---
title: A Received Attachment Was Identified by the Name Its Sender Chose
date: 2026-12-22
category: docs/solutions/runtime-errors/
module: Flutter chat and file saving
problem_type: runtime_error
component: frontend_stimulus
severity: medium
symptoms:
  - "A received file replaces one already in Downloads/Telepathy"
  - "A peer that reuses a file name changes what an earlier chat row opens"
  - "A save that finishes after its call adds a file to the next call"
  - "invoice\\u202Efdp.exe is shown as invoiceexe.pdf"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - lib/controllers/chat/chat_controller.dart
  - lib/core/files/file_name.dart
  - lib/core/files/saved_files_native.dart
  - lib/core/files/saved_files_web.dart
tags: [flutter, chat, attachments, file-names, bidi, downloads]
---

# A Received Attachment Was Identified by the Name Its Sender Chose

Findings: [SEC-004](../../findings/2026-12-19-security-audit/SEC-004-peer-attachment-auto-save-overwrites-existing-fi.md),
[SEC-005](../../findings/2026-12-19-security-audit/SEC-005-peer-attachments-are-auto-saved-to-downloads-tel.md),
[SEC-021](../../findings/2026-12-19-security-audit/SEC-021-non-image-attachments-bypass-the-chat-cache-boun.md),
[SEC-025](../../findings/2026-12-19-security-audit/SEC-025-web-attachment-download-uses-the-raw-peer-suppli.md),
[SEC-036](../../findings/2026-12-19-security-audit/SEC-036-ntfs-stream-syntax-survives-attachment-filename-.md),
[SEC-042](../../findings/2026-12-19-security-audit/SEC-042-failed-attachment-saves-retain-unbounded-peer-na.md),
[SEC-046](../../findings/2026-12-19-security-audit/SEC-046-peer-attachment-names-keep-unicode-bidi-override.md),
[SEC-051](../../findings/2026-12-19-security-audit/SEC-051-late-attachment-saves-restore-cleared-chat-state.md).

## Problem

The chat kept saved files in a map keyed by the name the sender chose, and saving wrote to
that name. Names kept text direction marks and characters Windows treats as syntax, and
could be longer than a file system allows. The web download used the name unchanged.
Nothing limited how much one contact could have saved.

## Solution

- Each `ChatEntry` holds its message and one `ChatAttachment` per file. Clearing the chat or
  dropping the oldest of 500 messages frees everything. A late save writes to a record nobody
  shows.
- `sanitizeFileName` in `lib/core/files/file_name.dart` is used for native saves, web
  downloads and the chat row. It removes folders, control characters and direction marks,
  replaces the characters Windows forbids, prefixes its device names, falls back to "attachment"
  when nothing is left (the base name of `/` is `/`), and shortens to 200
  bytes in front of the extension. U+200C and U+200D stay, because Persian, Indic scripts and
  emoji need them.
- `saveToDownloads` claims a name with `File.create(exclusive: true)` and adds a number when it
  is taken. Checking first and writing later would let two saves pick one name.
- A failed write deletes the partial file. The log holds the system error, because the path
  contains the peer's name.
- Nothing is written until the user saves the file. Until then it waits in memory, and each contact
  can have 200 files and 128 MiB waiting. Waiting files outlast the call, so a contact cannot call
  again to start over, and a file is not lost when the other side hangs up. A save that fails leaves
  the file waiting for another try.
- On the web `saveToDownloads` returns a file that only names the download, so a failed one is told apart
  and keeps waiting.
- Previews are limited to 50 and 64 MiB. Each keeps the whole image file it was decoded from.

## Tests

`test/controllers/chat/chat_controller_test.dart`, `test/core/files/file_name_test.dart`,
`test/core/files/saved_files_native_test.dart` and `test/widgets/chat/attachments/received_attachment_test.dart`.
`test/core/files/saved_files_web_test.dart` and `test/widgets/chat/attachments/received_attachment_web_test.dart` run in
Chrome.
