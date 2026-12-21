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

Chat is accepted only while the call that will write it is running, and it belongs to
that call. Since stage 5 of the [actor plan](../../plans/2026-12-12-001-refactor-telepathy-core-actors-plan.md)
each direct call has its own port:

1. The controller opens a fresh [call port](../../../rust/telepathy-core/src/internal/call/port.rs)
   on its session before the Connected callback. The port holds bounded chat and video
   queues of eight entries each and is keyed by the slot owner, including its generation.
2. `send_chat` checks the frame size, then requires the slot to hold `ActiveDirect` for
   the receiver and the receiver's current session to hold an open port for that owner.
   Otherwise it returns `ErrorKind::NoActiveCall` ("No active call with this contact")
   before taking the attachment bytes.
3. The send is raced, `biased`, against the port's `closed()`. When the controller
   exits it closes the port before any teardown, so a send waiting for capacity fails
   with `NoActiveCall`, and chat still queued is dropped with the call's queue.

## Why This Works

The port is created and destroyed with the call, so nothing queued for one call can be
read by another. Its closure is the signal that the call's controller has stopped
reading, and it fires before the slot is released. The slot generation in the owner
stops a hang-up and immediate re-dial from reusing the previous call's port.

Messages accepted in the last moment of a call and not yet written when it ends are
dropped. That matches a message in flight when a connection closes; delivering them into
a different call was the bug.

Before stage 5 the session owned one long-lived chat channel. The controller drained it
on start and the video command registration served as the gate. The per-call port
removes both.

## Contract Change

`send_chat` without a session previously returned `Ok(())` and dropped the message;
with a session and no call it queued or blocked. Both now return `NoActiveCall`. The
Flutter chat widget is enabled only while a direct call is active and already shows
send errors in a "Message Send Failed" dialog; the CLI reports the text as `AckErr`.
`ErrorKind` is not mirrored to Dart (`DartError` carries only the message), so no
binding regeneration is needed.

## Prevention

- A channel that only one task reads must not be fed while that task is absent. Give the
  consumer the channel and close it when the consumer stops (here the per-call port),
  and never await capacity without racing that closure.
- `race_protocol_transport_chat_queued_at_hang_up_is_not_flushed_into_the_next_call` holds
  A's controller in the write of a large chat to a scripted peer that stops reading
  (`scripted_peer.rs`), fills the channel, hangs up, and checks both the blocked send and
  the next call. It parked A's `message_received` callback until 2026-12-18, when chat
  delivery stopped holding the controller.

## Related Issues

- [Terminal Call States Must Follow Slot Release](terminal-call-state-before-slot-release-2026-08-05.md)

