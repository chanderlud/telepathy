---
title: A Room Member Went Silent After Leaving and Rejoining on the Same Connection
date: 2026-12-26
category: docs/solutions/runtime-errors/
module: telepathy-core rooms
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "A member leaves a room and comes back. The others still see the member in the room but hear nothing"
  - "The returned member gets no audio from the others either"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/room/controller/
tags: [rooms, audio-output, rejoin, connection-id, race]
---

# A Room Member Went Silent After Leaving and Rejoining on the Same Connection

Finding: FIX-14 of the [backend design audit](../../findings/2026-12-25-backend-design-audit/REGISTER.md).

## Problem

The room controller runs one output task for each member and keeps it in a map under the id of the
member's connection. A task that ends reports that id, and the controller then retires the entry and
stops sending to the connection.

A member that leaves the room and rejoins keeps its session, so the new task runs on the same
connection and has the same id. When the rejoin was handled before the old task's report, the
report retired the new task. The member stayed in the member list, and audio stopped both ways.

The gap is short, but the controller widens it whenever it waits for something else, such as opening
the speaker for another member.

## Solution

Each entry gets a number when it is created. The task reports the number with the connection id, and
the controller ignores a report whose number is not the current entry's.

## Pitfall

A connection id names a connection, and one connection can carry several stays in a room. A task that
reports its own end has to name itself.

## Tests

`room::members::rejoined_leg::a_member_that_rejoins_on_its_session_is_heard_again` holds the listener's room in
the opening of a speaker while a member leaves and rejoins, so the rejoin is always handled first.
