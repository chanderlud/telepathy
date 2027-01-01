---
title: Events Piled Up for a Frontend That Had Stopped Answering
date: 2026-12-28
category: docs/solutions/runtime-errors/
module: telepathy-core frontend events
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "The memory of the app grows while its frontend is stopped and a peer joins, connects or calls again and again"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/frontend_events/mod.rs
  - rust/telepathy-core/src/engine/room/controller/
tags: [rooms, session-status, accept-prompt, frontend-events, backpressure, memory, resource-limit]
---

# Events Piled Up for a Frontend That Had Stopped Answering

Findings: MS-ROOMS-14, MS-ROOMS-20 and MS-ROOMS-21 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/rooms.md).

## Problem

Every `Connected`, `RoomJoin` and `RoomLeave` was handed to the frontend at once and kept until it
answered or the room ended. The other member decides how often it joins and leaves.

Session statuses and accept prompts had the same problem. A contact decides how often it connects, and it
can withdraw a call and call again, each time with a ringtone of up to 4 MiB.

## Solution

`FrontendEvents::room_state` hands over one state of a member at a time. Until the frontend has
answered it, only the member's latest state waits. The room's `Connected` works the same way. A
frontend that wakes up hears the state it was sent first and then the last one. Once the room has
ended, a state that still waits is dropped, so none follows `CallEnded`.

Session statuses work the same way for each peer. A status keeps its place before a later call or prompt,
and the manager's `Stopped` drops the ones that wait. A status that a dial waits for goes out at once.

After three unanswered prompts the next one waits. If its call ends first, the frontend hears of neither.

## Pitfall

Dropping the future of an unanswered callback frees only the core's side. The bridge has already posted
the message to Dart, and it keeps an entry for the call until Dart answers. To bound both, an event has
to be held back before it is handed over.

Something that waits for an answer bounds itself and must not hold anything back. A frontend can answer
a dial's `Connecting` late and still needs to hear of a session that the peer opens meanwhile.

## Tests

- `engine::frontend_events::tests::rooms::a_sleeping_frontend_holds_two_states_per_room_member_and_wakes_up_to_the_last`
- `engine::frontend_events::tests::rooms::no_state_of_a_room_follows_its_end_and_the_next_room_starts_afresh`
- `engine::frontend_events::tests::statuses::a_sleeping_frontend_holds_two_statuses_per_peer_and_wakes_up_to_the_last`
- `engine::frontend_events::tests::statuses::a_status_that_a_dial_waits_for_neither_waits_nor_holds_back_later_ones`
- `engine::frontend_events::tests::statuses::a_status_stays_ahead_of_the_calls_and_prompts_after_it`
- `engine::frontend_events::tests::statuses::no_status_of_a_manager_lifetime_follows_its_end`
- `engine::frontend_events::tests::prompts::a_sleeping_frontend_gets_three_prompts_and_then_the_one_that_still_rings`
- `frontend::stalled_frontend::a_frontend_that_slept_through_calls_gets_the_one_that_still_rings`
