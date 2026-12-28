---
title: Room Events Piled Up for a Frontend That Had Stopped Answering
date: 2026-12-28
category: docs/solutions/runtime-errors/
module: telepathy-core frontend events
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "The memory of the app grows during a room while its frontend is stopped"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/frontend_events.rs
  - rust/telepathy-core/src/internal/room/controller.rs
tags: [rooms, frontend-events, backpressure, memory, resource-limit]
---

# Room Events Piled Up for a Frontend That Had Stopped Answering

Finding: MS-ROOMS-14 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/rooms.md).

## Problem

Every `Connected`, `RoomJoin` and `RoomLeave` was handed to the frontend at once and kept until it
answered or the room ended. The other member decides how often it joins and leaves.

## Solution

`FrontendEvents::room_state` hands over one state of a member at a time. Until the frontend has
answered it, only the member's latest state waits. The room's `Connected` works the same way. A
frontend that wakes up hears the state it was sent first and then the last one. Once the room has
ended, a state that still waits is dropped, so none follows `CallEnded`.

## Pitfall

Dropping the future of an unanswered callback frees only the core's side. The binding has already
posted the message to Dart, where it stays until the isolate runs. To bound both sides, an event has to
be held back before it is handed over. Session statuses still only drop the future, so a contact that
reconnects again and again still adds messages on Dart's side. That was read and not measured.

## Tests

- `frontend_events::tests::a_sleeping_frontend_holds_two_states_per_room_member_and_wakes_up_to_the_last`
- `frontend_events::tests::no_state_of_a_room_follows_its_end_and_the_next_room_starts_afresh`
