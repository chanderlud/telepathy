---
title: The Core Joined a Different Room Than the One It Was Given
date: 2026-12-27
category: docs/solutions/runtime-errors/
module: telepathy-core rooms
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "A client waits alone in a room whose member list has a typing error or lists a member twice"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/room/join/mod.rs
  - rust/telepathy-core/src/engine/room/registry/
  - rust/telepathy-core/src/flutter/peer_ids.rs
tags: [rooms, room-hash, validation, telepathy-cli]
---

# The Core Joined a Different Room Than the One It Was Given

Findings: MS-ROOMS-07 and MS-ROOMS-08 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/rooms.md).

## Problem

Members recognize a room by a hash of its member list. The join left out a member ID that it could
not read. The hash combined the members with XOR, so a member listed twice cancelled itself out. In
both cases the hash was one that no other member computes.

The app checks its input and removes repeats. `telepathy-cli` passes the list on as it is.

## Solution

- A room with a member ID that cannot be read is refused.
- `room_hash` takes a set. The bridge function that names saved rooms uses the same definition. The
  value for a list without repeats is unchanged, and a test pins it, because released apps compare it.

## Tests

- `room::members::limit::a_room_with_a_member_id_that_cannot_be_read_is_refused`
- `room::registry::tests::a_member_listed_twice_does_not_change_the_room`
- `room::registry::tests::the_hash_of_a_room_stays_what_other_versions_compute`
- `flutter::peer_ids::tests::a_saved_room_has_the_hash_of_the_room_that_is_joined`
