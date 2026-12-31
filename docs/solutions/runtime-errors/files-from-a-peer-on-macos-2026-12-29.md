---
title: What a Mac Does With a File From a Peer
date: 2026-12-29
category: docs/solutions/runtime-errors/
module: Received files
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "Open on a received .fileloc starts a program without a warning"
  - "Gatekeeper does not check a program that a peer sent"
  - "A received .DS_Store is saved and never shown"
root_cause: missing_validation
resolution_type: code_fix
related_components:
  - lib/core/files/file_name.dart
  - lib/core/files/saved_files_native.dart
  - macos/Runner/Info.plist
tags: [macos, attachments, quarantine, gatekeeper, fileloc, file-names]
---

# What a Mac Does With a File From a Peer

Findings: [MS-FLUTTER-76, 77 and 78](../../findings/2026-12-27-mutation-stress-campaign/flutter.md).

## Problem

- macOS has small files that only name a place, and opening one opens that place. With
  `.fileloc` it can be a program on the Mac or on a network share. The app warns before it opens a
  type that can run code, but knew only `.webloc`.
- macOS checks a program from elsewhere because the app that saved it marked it as downloaded. A
  sandboxed app gets that mark for free. The released app is not signed, so it has no sandbox and
  its files had no mark.
- The list of saved files hides what Finder and Explorer keep in a folder. A peer could use these
  names for a file that the user can neither see nor delete there.

## Solution

All seven location types of macOS count as files that can run code. `LSFileQuarantineEnabled` in
`Info.plist` makes macOS mark every file that the app writes. `sanitizeFileName` puts an underscore in
front of the hidden names, as it does for the device names of Windows.

## Prevention

Ask the system for its own list when a list of file types has to be complete. For macOS that is the
`Info.plist` of `CoreTypes.bundle`. When the app hides a name, the same rule has to decide what a peer
may call a file. `isFolderMetadata` is that rule.
