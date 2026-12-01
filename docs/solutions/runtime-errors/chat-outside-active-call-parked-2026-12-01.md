---
title: Chat Must Be Gated on the Live Call Controller
date: 2026-12-01
category: docs/solutions/runtime-errors/
module: telepathy-core chat transport
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "send_chat never returns after eight messages to a connected contact with no call"
  - "Chat typed outside a call (or just before hanging up) appears inside a later, unrelated call with the new call's timestamp"
  - "Chat to a room member parks and then blocks the same way"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - chat
  - call-controller
  - call-slot
tags: [chat, mpsc, backpressure, call-controller, call-slot, generation, concurrency, race-hunt]
---

# Chat Must Be Gated on the Live Call Controller

## Problem

`TelepathyHandle::send_chat` looked up the peer's `SessionState` and awaited
`message_sender.send(..)` on the session's bounded (8) chat channel. That channel lives
as long as the session, but only a direct call's `call_controller` reads it. With a
session and no call, the first eight messages were accepted and parked, and the ninth
blocked forever. The parked messages were then written to the peer by the next call's
controller, so they showed up inside an unrelated later call. Messages accepted just
before a hang-up, which the controller had not written yet, were flushed into the next
call the same way.

Findings: [protocol_transport-1 and protocol_transport-2](../../findings/2026-12-01-core-race-hunt/protocol_transport.md).

## Symptoms

- `race_protocol_transport_send_chat_blocks_forever_without_active_call`: the ninth
  `send_chat` was still pending after 5 s.
- `race_protocol_transport_stale_chat_is_flushed_on_the_next_call`: B received
  `"typed-before-any-call"` during a call placed after the message was sent.

## Solution

Chat is accepted only while the call controller that will read it is running, and it
belongs to that call:

1. `send_chat` snapshots the call slot and requires `ActiveDirect` for the receiver,
   then requires `SessionState::video_commands(owner)`. That per-call registration is
   opened by `CallVideo::new` inside `call_controller`, keyed by the slot owner
   (including its generation), and closes when the controller returns. Without it the
   call returns `ErrorKind::NoActiveCall` ("No active call with this contact").
2. The channel send is raced, `biased`, against that registration's `closed()`. A
   send waiting for capacity when the call ends fails with `NoActiveCall` instead of
   landing in the next call.
3. `call_controller` drains the session channel with `try_recv` before
   `CallVideo::new` opens the registration. Anything still in the channel at that point
   was accepted for an earlier call that ended before writing it.

## Why This Works

The registration is the only signal that both proves "a controller for this exact call
is reading" and fires when that stops. Because the drain runs before the registration
opens, a message accepted for the new call can never be drained, and a message accepted
for an old call can never survive into the new one: its send either completed before
the old controller exited (drained at the next start) or observes `closed()` first.
The slot generation in the owner snapshot stops a hang-up and immediate re-dial from
reusing a stale registration.

Messages accepted in the last moment of a call and not yet written when it ends are
dropped. That matches a message in flight when a connection closes; delivering them into
a different call was the bug.

## Contract Change

`send_chat` without a session previously returned `Ok(())` and dropped the message;
with a session and no call it queued or blocked. Both now return `NoActiveCall`. The
Flutter chat widget is enabled only while a direct call is active and already shows
send errors in a "Message Send Failed" dialog; the CLI reports the text as `AckErr`.
`ErrorKind` is not mirrored to Dart (`DartError` carries only the message), so no
binding regeneration is needed.

## Prevention

- A channel that only one task reads must not be fed while that task is absent. Gate the
  producer on a token the consumer owns and drops (here the per-call command
  registration), and never await capacity without racing that token.
- `race_protocol_transport_chat_queued_at_hang_up_is_not_flushed_into_the_next_call` parks
  A's `message_received` callback to hold the controller, fills the channel, hangs up, and
  checks both the blocked send and the next call.

## Related Issues

- [Terminal Call States Must Follow Slot Release](terminal-call-state-before-slot-release-2026-08-05.md)

