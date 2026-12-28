---
title: An Audio Driver That Panics in a Room Kept the Call Slot Taken
date: 2026-12-28
category: docs/solutions/runtime-errors/
module: telepathy-core rooms
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "Every later call or room fails with a call already active, although none is on screen"
  - "Hanging up a room returns after its time limit and the room is still there"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/room/controller.rs
tags: [rooms, call-slot, panic, audio-devices, teardown]
---

# An Audio Driver That Panics in a Room Kept the Call Slot Taken

Finding: MS-ROOMS-24 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/rooms.md).

## Problem

The room controller opens the microphone and each member's speaker on its own task. It releases the call
slot in `cleanup_room_controller`, after `drive` has returned. A panic inside `drive` skipped that. The
room stayed installed without a controller, and the slot stayed taken until the app was restarted.

## Solution

`RoomController::run` catches a panic of `drive` and then cleans up as after any other end. The workers
live outside `drive`, so their tasks are still joined. The frontend hears that the call ended
unexpectedly.

The web build aborts on a panic, so nothing changes there.

## Tests

- `room::controller::tests::a_driver_that_panics_on_a_speaker_ends_the_room`
- `room::controller::tests::a_driver_that_panics_on_the_microphone_ends_the_join`
