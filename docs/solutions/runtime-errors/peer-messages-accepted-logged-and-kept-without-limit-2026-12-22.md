---
title: Any Peer Message That Fit a Frame Was Accepted, Logged and Kept
date: 2026-12-22
category: docs/solutions/runtime-errors/
module: telepathy-core chat, rooms and logging
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "A 1 MiB chat message blocks the app's UI for seconds"
  - "One frame delivers hundreds of thousands of empty attachments"
  - "A pasted room of any size starts dialing every member"
  - "The trace file holds chat text and attachment bytes"
  - "The in-app console and the trace files only grow"
root_cause: missing_validation
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/call/chat/mod.rs
  - rust/telepathy-core/src/engine/room/join/mod.rs
  - rust/telepathy-core/src/engine/session/messages/mod.rs
  - rust/telepathy-core/src/flutter/logging/mod.rs
  - lib/core/logging/console.dart
  - lib/widgets/contacts/add_entry/
tags: [chat, attachments, rooms, limits, logging, tracing, privacy, retention]
---

# Any Peer Message That Fit a Frame Was Accepted, Logged and Kept

Findings: [SEC-005](../../findings/2026-12-19-security-audit/SEC-005-peer-attachments-are-auto-saved-to-downloads-tel.md),
[SEC-006](../../findings/2026-12-19-security-audit/SEC-006-peer-chat-text-is-unbounded-up-to-the-8-mib-sess.md),
[SEC-009](../../findings/2026-12-19-security-audit/SEC-009-saved-contact-can-grow-the-dart-in-memory-log-li.md),
[SEC-018](../../findings/2026-12-19-security-audit/SEC-018-unexpected-active-call-messages-are-logged-with-.md),
[SEC-019](../../findings/2026-12-19-security-audit/SEC-019-clear-attachments-retains-peer-sized-attachment-.md),
[SEC-026](../../findings/2026-12-19-security-audit/SEC-026-pasted-room-details-eagerly-render-unbounded-mem.md),
[SEC-028](../../findings/2026-12-19-security-audit/SEC-028-pasted-room-details-allow-unbounded-member-cardi.md),
[SEC-031](../../findings/2026-12-19-security-audit/SEC-031-admitted-peers-can-amplify-unredacted-messages-i.md),
[SEC-042](../../findings/2026-12-19-security-audit/SEC-042-failed-attachment-saves-retain-unbounded-peer-na.md).

## Problem

The 8 MiB session frame was the only limit on a chat message. Text layout costs
grow faster than the text, and an empty attachment costs a few wire bytes. Rooms had
no limit, and the room form drew every pasted member. Cleared attachments kept their
allocations, because `truncate(0)` keeps capacity.

Seven places also logged an unexpected `ProtocolMessage` with its derived `Debug`,
which copied the content into the trace file. Any room member could repeat it, and no
log store had a retention limit.

## Solution

- `chat_is_within_limits` allows 64 KiB of text, 50 attachments and 1 KiB names.
  `send_chat` refuses more before it takes the attachment bytes. The call controller
  drops more on receipt, logs the sizes and keeps the call.
- `RoomJoins::join` refuses more than 256 members, counting the local user, before it
  parses them or takes the call slot. The room form has the same limit and one of 256
  characters for the name, and checks both before it validates each member.
- `ProtocolMessage`, `Attachment` and `VideoEnvelope` print sizes in place of
  payloads. The match names every variant and field, so a new one needs a decision.
- The console keeps 1,000 entries of 4,096 UTF-16 units, a frontend record keeps
  16 KiB, and seven daily trace files stop at 64 MiB each. The appender has no size
  limit, so a small writer checks the file's length before each record. That also
  counts records from an earlier run on the same day.
- A session logs its first ten unexpected or unreadable messages and, at its end, how many
  there were. Without that, small messages could fill the day's file and hide what followed.

## Prevention

- Keep the chat check out of `read_message`, where an error ends the session. Do not
  end a session on an unexpected message either, because a chat that crosses a hang-up
  reaches the idle loop in ordinary use.
- Test receipt with a scripted peer, because `send_chat` cannot produce an oversized
  message.
- Load saved rooms whatever their size. A save writes only the rooms that loaded, so
  refusing one would delete it.
- Trace files need their own directory, because the appender deletes by name prefix.
