---
title: A Room That Ended With Its Manager Lifetime Was Not Reported
date: 2026-12-28
category: docs/solutions/runtime-errors/
module: telepathy-core rooms
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "The app shows a room and its timer although the room has ended and the microphone is closed"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/room/registry.rs
  - rust/telepathy-core/src/internal/runtime/manager/iteration.rs
tags: [rooms, session-manager, call-ended, drain]
---

# A Room That Ended With Its Manager Lifetime Was Not Reported

Finding: MS-ROOMS-17 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/rooms.md).

## Problem

When a manager lifetime ends, its drain ends the room through `RoomRegistry::reset_active`. The
room's controller saw the same signals as for a hang-up, after which it reports nothing. The frontend
keeps a room until it hears `CallEnded`.

A lifetime ends during a room when a worker panics or when `set_identity` replaces the runtime. The
app refuses every other way while a call is active.

## Solution

`reset_active` marks the room as ended by the manager and leaves it installed until its controller
has cleaned up, as a hang-up does. The controller's `finish` then ends the call slot with the notice
of a stopped session. A room that the user had already left stays silent.

## Tests

- `room::lifecycle::a_room_that_ends_with_its_manager_lifetime_is_reported`
- `room::registry::tests::handshake_rechecks_active_membership_after_revocation_and_publication`
