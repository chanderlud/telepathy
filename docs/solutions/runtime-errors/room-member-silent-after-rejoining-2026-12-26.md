---
title: A Member Who Rejoined a Muted Room Never Heard It
date: 2026-12-26
category: docs/solutions/runtime-errors/
module: telepathy-core room audio
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "A room member who left and rejoined shows as present but hears nothing from one person"
  - "The person who cannot be heard was muted while the member rejoined"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/media/connections/
  - rust/telepathy-core/src/engine/room/controller/
tags: [rooms, audio, mute, rejoin, ordering]
---

# A Member Who Rejoined a Muted Room Never Heard It

## Problem

The room controller told the audio uplink about joins and leaves through two lists, one of added and
one of removed connections. The uplink reads them when it sends, and a muted user sends only a
keepalive every ten seconds. A member who left and rejoined on the same connection in between was in
both lists. The uplink applied the removals last, so it dropped the new leg, and nothing added it
again.

## Solution

`RoomConnectionRegistry` keeps one list of changes in the order they happened, and the uplink takes
and applies all of them at once. A removal still holds the connection itself, because its
`stable_id` is an address that a later connection could get.

## Pitfalls

- Applying removals before additions is not enough with two lists. A leg that was added and removed
  again before the uplink sent would come back.
- An ordinary leave keeps the connection open so that the member can rejoin on it. Any state keyed
  by the connection must allow for a second leg on it.

## Test coverage

- `a_member_that_rejoins_a_muted_room_hears_it_after_unmute` in `call/scripted_call/room_offers.rs`.
- `test_room_member_that_rejoined_while_muted_hears_the_unmute` in the system tests.
