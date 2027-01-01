---
title: A Room Leg That Ended Dropped the Next Room's Trigger
date: 2026-12-27
category: docs/solutions/runtime-errors/
module: telepathy-core rooms
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "After leaving and rejoining a room at once, a member can take up to 30 seconds to appear"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/session/state/
  - rust/telepathy-core/src/engine/session/room_handshake/mod.rs
  - rust/telepathy-core/src/engine/runtime/room_dials/mod.rs
tags: [rooms, rejoin, notify, generation, backoff]
---

# A Room Leg That Ended Dropped the Next Room's Trigger

Findings: MS-ROOMS-05 and MS-ROOMS-06 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/rooms.md), and
room_controller-4 of the
[core race hunt](../../findings/2026-12-01-core-race-hunt/room_controller.md).

## Problem

Joining a room asks the session of each member to offer it. A session that was just leaving the
previous room dropped every such request, without looking at which room it was for. The other member
then had to offer the room. It does that with a backoff which grew each time the member was away and
never started over, so it could be at its longest wait of 30 seconds.

## Solution

- `SessionState::discard_room_reconcile` drops a request only for the room that ended.
- A member that is admitted starts the backoff over.

## Pitfall

A `Notify` that carries a generation beside it must be drained by that generation. Here the generation
alone decides, and the idle loop ignores a permit without one.

## Tests

- `engine::session::state::tests::a_room_that_ends_discards_only_a_request_to_offer_itself`
- `runtime::room_dials::tests::an_admission_starts_the_rearm_backoff_over`
