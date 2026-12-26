---
title: A Peer That Stopped Reading Held the Call, the Session and Shutdown
date: 2026-12-22
category: docs/solutions/runtime-errors/
module: telepathy-core session control stream
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "end_call returns after five seconds with the slot still ActiveDirect"
  - "Two peers that send each other a 6 MiB attachment at once receive neither"
  - "shutdown never returns while a contact does not read its control stream"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/session/control_writer.rs
  - rust/telepathy-core/src/internal/call/controller/mod.rs
  - rust/telepathy-core/src/internal/session/idle.rs
  - rust/telepathy-core/src/internal/session/negotiation/outgoing.rs
tags: [session, call, backpressure, quic, flow-control, deadlock, teardown]
---

# A Peer That Stopped Reading Held the Call, the Session and Shutdown

Finding: [SEC-041](../../findings/2026-12-19-security-audit/SEC-041-peer-stalled-control-stream-writes-prevent-hang-.md).

## Problem

Every control message was written inline, inside the `select!` arm that decided to
send it. QUIC takes stream data only as fast as the peer reads, so the arm could wait
forever, and nothing else in that loop ran. Two honest peers that were both writing
more than a flow-control window also stopped reading, which is a deadlock.

A timeout around the write would have turned the deadlock into a failed call.

## Solution

`ControlWriter` owns the send half on its own task. Sessions and calls queue messages
and carry on.

- The controller takes the next chat only when the queue is empty, so a hang-up still
  drops unsent chat.
- The caller's answer window starts when its offer has first been written. A replacement session that
  writes the offer again starts with the recorded deadline.
- The queue holds one chat and one offer of the largest size. Overflow, a failed write
  or 30 seconds without progress closes the connection. Every loop already reads from
  the session, so each sees the failure there.
- A session that ends finishes the stream and waits up to a second for the peer to
  acknowledge it, after it lets a deferred candidate take over. A call started in that second waits for
  the candidate or for the session to go, because this session would drop it without a word.

## Testing

A scripted peer with a receive window of four bytes stalls every frame, and makes a
missing flush at session exit fail reliably. With an ordinary window the last message
usually arrives before the close, so the test passes by luck.

## Prevention

Do not await the peer in a task that owns a call slot, a session or a shutdown. Queue
the work and give the queue a bound and a progress timeout.
