---
title: A Room Member That Joined Late Was Never Dialed
date: 2026-12-27
category: docs/solutions/runtime-errors/
module: telepathy-core room dial scheduler
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "Two members of a room both wait in it alone when one of them joined more than a minute after the other"
  - "In a large room, a member that is online takes many minutes to appear"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/runtime/room_dials/mod.rs
  - rust/telepathy-core/src/engine/session/connect.rs
tags: [rooms, room-dial-scheduler, retry-budget, fairness, backoff, dial-timeout]
---

# A Room Member That Joined Late Was Never Dialed

Findings: MS-ROOMS-02 and MS-ROOMS-03 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/rooms.md).

## Problem

Of two room members, only the one with the lower key dials. Three limits of its scheduler could keep
a member out of the room.

- It gave up after ten failed dials, which takes about a minute. A member that is no contact and came
  online later had no session with the other and does not dial, so nothing ever connected the two.
- Four dials ran at once, and the scheduler took ready members in hash order. Members that failed
  became ready again within a second or so, and the same few could take every place.
- A dial to a member that does not answer ran for iroh's 30 seconds.

## Solution

- A member is dialed for as long as the room is open. The wait between two dials grows to 30 seconds.
- The member that has waited longest is dialed first.
- A room dial ends after ten seconds (`ROOM_DIAL_TIMEOUT`), and sixteen run at once.

In a room of 256 members where everyone else is away, each member now gets its first dial within 160
seconds. With four places of 30 seconds each, one round took 32 minutes.

## Why there is no limit any more

The limit came with the first version of the scheduler, to bound the work for an unreachable peer.
That bound is right for a contact, which can dial back. In a room the other side never dials. The
work is bounded by the places and the backoff instead. The finding lists what that costs.

## Pitfall

A retry budget needs someone else who can restart the work once it is used up. When only one side
acts, use a longest wait instead.

## Tests

The scheduler tests reconcile before every launch, as the manager does.

- `an_absent_member_is_dialed_at_the_longest_backoff_until_it_comes`
- `every_member_is_dialed_before_an_unreachable_one_is_dialed_again`
- `a_member_of_the_largest_room_is_dialed_within_three_minutes`
- `room::members::dialing::a_silent_room_member_is_given_up_before_its_connection_times_out`
