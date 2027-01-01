---
title: The Composer Accepted Files That No Message Could Carry
date: 2026-12-22
category: docs/solutions/runtime-errors/
module: Flutter chat composer
problem_type: runtime_error
component: frontend_stimulus
severity: low
symptoms:
  - "A file between 8 and 50 MiB is accepted and then always fails to send"
  - "One pasted image is attached twice"
root_cause: missing_validation
resolution_type: code_fix
related_components:
  - lib/controllers/chat/chat_controller.dart
  - lib/controllers/chat/chat_input_controller.dart
  - lib/controllers/chat/clipboard_extensions.dart
tags: [flutter, chat, file-picker, clipboard, limits]
---

# The Composer Accepted Files That No Message Could Carry

Findings: [SEC-022](../../findings/2026-12-19-security-audit/SEC-022-outgoing-attachment-retention-has-no-aggregate-b.md),
[SEC-023](../../findings/2026-12-19-security-audit/SEC-023-pasted-clipboard-images-are-fully-read-before-th.md),
[SEC-024](../../findings/2026-12-19-security-audit/SEC-024-path-backed-attachment-picks-are-read-whole-into.md).

## Problem

The composer took files up to 50 MiB and any number of them. A message is one 8 MiB frame with at most 50 files, so larger ones were read, kept and then always failed to send. Clipboard images were read whole before their size was checked, and one image offered in two formats was attached twice.

## Solution

`ChatStateController.addAttachment` is the only way in. It checks the reported size, counts the bytes that arrive, and checks again before attaching, because picks and pastes overlap. 128 KiB of the frame is kept for the text and names. A clipboard stream has to be requested inside the `getFile` callback, so `readFile` runs the whole read there.

Picks and pastes that overlap each buffer up to the draft limit before the last check. Only the user can start
them, so that is accepted.

## Tests

`test/widgets/chat/composer/chat_paste_limits_test.dart` and `chat_pick_race_test.dart`.
