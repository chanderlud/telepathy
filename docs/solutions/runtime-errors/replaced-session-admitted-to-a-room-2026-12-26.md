---
title: A Replaced Session Was Admitted to a Room
date: 2026-12-26
category: docs/solutions/runtime-errors/
module: telepathy-core room controller
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "A room member shows as present although only their old connection had joined"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/room/controller/
  - rust/telepathy-core/src/engine/room/registry/
tags: [rooms, collisions, race, teardown]
---

# A Replaced Session Was Admitted to a Room

Findings: ROOMX-03, ROOM-01, ROOM-03 and ROOMX-04 of the
[backend design audit](../../findings/2026-12-25-backend-design-audit/README.md).

## Problem

The room controller checked that a joining session was current and then opened a speaker for it. A
slow device leaves time for another connection to replace that session. The controller admitted the
old one and reported the member as present. Membership settled only when the new session joined.

## Solution

- The controller checks the session again after the speaker has opened. Nothing is awaited between
  that check and the admission.
- `retire_leg` takes a member's leg out of the room. It replaced four copies of the same steps.
- `RoomRegistry::live` is the one place that decides whether a room is live. A room that is ending
  stays installed until its controller has cleaned up, and is not live.

## Pitfalls

- An ordinary leave must not close the connection, because the member can rejoin on it. Only a
  replaced leg and a canceled admission close it.
- `contains` still counts the members of a room that is ending, so their sessions are recognized.

## Prevention

Check who owns a resource after the last wait before using it, not only before the first one.

## Test coverage

- `roomx_03_a_session_replaced_while_its_speaker_opens_is_not_admitted` in `room/members/replaced_session.rs`.
- `a_new_room_drops_the_handles_of_finished_ones` in `rust/telepathy-core/src/engine/room/join/mod.rs`.
