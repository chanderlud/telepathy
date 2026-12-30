---
title: A Room Kept a Member Whose Session Stopped at Its Admission
date: 2026-12-28
category: docs/solutions/runtime-errors/
module: telepathy-core rooms
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "A member whose contact was deleted as it joined stays in the list of the room"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/session/room_handshake/mod.rs
  - rust/telepathy-core/src/engine/room/controller/
tags: [rooms, admission, cancellation, select]
---

# A Room Kept a Member Whose Session Stopped at Its Admission

Finding: MS-ROOMS-16 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/rooms.md).

## Problem

A room handshake waits for its admission and for the end of its session, and looks at the session
first. When both had happened it returned as if it had never been admitted. The controller had
already added the member, and only the handshake tells it that a member leaves.

## Solution

A handshake that gives up closes the admission and reads it once more. If the controller had admitted
the member, the handshake sends `Leave`.

## Pitfall

A `select!` that prefers cancellation can discard a result that the other side has already acted on.
Close the channel and read it again before giving up.

## Tests

- `session::room_handshake::tests::a_member_whose_session_stops_at_its_admission_leaves_the_room`
  plays the controller, so both events are ready when the handshake looks.
- `session::room_handshake::tests::an_admission_that_races_with_the_end_of_a_session_is_refused_or_undone`
- `engine::room::controller::tests::an_admission_that_nobody_takes_leaves_the_room_as_it_was`
