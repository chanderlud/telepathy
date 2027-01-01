---
title: A Room Published Between Two Manager Lifetimes Held Shutdown Forever
date: 2026-12-27
category: docs/solutions/runtime-errors/
module: telepathy-core rooms
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "shutdown() never returns, and the process has to be killed"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/handle/calls.rs
  - rust/telepathy-core/src/engine/room/join/mod.rs
  - rust/telepathy-core/src/engine/runtime/manager/iteration/mod.rs
tags: [rooms, shutdown, session-manager, join-room, race]
---

# A Room Published Between Two Manager Lifetimes Held Shutdown Forever

Finding: MS-ROOMS-01 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/rooms.md). It
confirms room-2-2 of the [network race audit](../../findings/2026-12-18-network-race-audit/room-2.md).

## Problem

Shutdown ended rooms in two places. It cancelled a join that was not published, and the drain of the
manager's lifetime ended a published room. A join can outlive the lifetime it started in. When it
published after that lifetime had drained, and the next one was still starting at shutdown, the next
one had nothing to drain. Shutdown then waited for the room's controller, which nobody had told to
end.

## Solution

Shutdown ends the live room itself once the manager has exited, and then joins the controllers. By
then a join that is not published has been cancelled and cannot publish any more.

## Pitfall

A room does not belong to a manager lifetime. Whatever waits for its controller has to end the room.

## Tests

`room::join::shutdown::a_room_published_between_two_manager_lifetimes_ends_at_shutdown` holds the
microphone's opening across a change of identity and the next lifetime in its `Starting` event.
