---
title: An Audio Driver That Panics Kept the Call Slot Taken
date: 2026-12-28
category: docs/solutions/runtime-errors/
module: telepathy-core calls and rooms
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
  - rust/telepathy-core/src/internal/call/controller/mod.rs
tags: [rooms, direct-calls, call-slot, panic, audio-devices, teardown]
---

# An Audio Driver That Panics Kept the Call Slot Taken

Findings: MS-ROOMS-24 and MS-ROOMS-25 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/rooms.md).

## Problem

The room controller opens the microphone and each member's speaker on its own task. It releases the call
slot in `cleanup_room_controller`, after `drive` has returned. A panic inside `drive` skipped that. The
room stayed installed without a controller, and the slot stayed taken until the app was restarted.

A direct call opens its devices on the session's task, when it already holds the slot as an active call.
The panic ends the session, and the manager restarts. The drain of a manager lifetime leaves active calls
to their controllers, and this one was gone.

## Solution

`RoomController::run` catches a panic of `drive` and then cleans up as after any other end. The workers
live outside `drive`, so their tasks are still joined. The frontend hears that the call ended
unexpectedly.

`DirectCalls::call_handshake` catches the panic of a call, hides the overlay, ends the call and then lets the
panic go on. The manager still restarts, because the session has lost its reader.

The web build aborts on a panic, so nothing changes there.

## Tests

- `room::controller::tests::a_driver_that_panics_on_a_speaker_ends_the_room`
- `room::controller::tests::a_driver_that_panics_on_the_microphone_ends_the_join`
- `runtime::manager_states::a_driver_that_panics_on_the_speaker_ends_the_call_and_the_next_one_connects`
