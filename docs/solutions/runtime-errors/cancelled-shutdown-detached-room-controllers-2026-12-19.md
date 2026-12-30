---
title: A Cancelled Shutdown Must Not Lose the Room Controllers It Was Joining
date: 2026-12-19
category: docs/solutions/runtime-errors/
module: telepathy-core shutdown
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "A retried shutdown() returns while a room controller is still tearing down, with the call slot still RoomCall"
  - "The CLI sometimes hangs on exit after SIGINT interrupted a shutdown, waiting for blocking device work of a detached controller"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/room/join/mod.rs
  - rust/telepathy-cli/src/runner/mod.rs
tags: [shutdown, cancellation, join-handle, room-controller, cli, sigint]
---

# A Cancelled Shutdown Must Not Lose the Room Controllers It Was Joining

## Problem

`TelepathyHandle::shutdown()` joins the manager, then every room controller,
then flushes frontend events. `RoomJoins::join_controllers` drained the
controller handles into a local list before awaiting them. A shutdown future
dropped while it waited there (a frontend that times out its shutdown, or the
CLI on SIGINT) dropped the handles it had not reached yet. Dropping a Tokio
`JoinHandle` detaches its task, so those controllers kept running unowned, and
a second `shutdown()` found an empty list and returned at once: before the
controller had closed its devices or released the call slot.

In the CLI this showed up as an occasional hang on exit after SIGINT: the
retried shutdown returned early, and the runtime's drop then waited for the
detached controller's blocking device work.

## Solution

`join_controllers` holds the controller list for the whole join and removes a
handle only after it completed, the pattern `ManagerHandle::join` already used
for the manager task. A dropped shutdown leaves every unfinished controller
registered, and the next `shutdown()` waits for it. Two concurrent shutdowns
serialize on the same lock. Registration is sealed before the join, so holding
the lock blocks no new controller.

The CLI now shuts down on every SIGINT, including one that interrupted a
shutdown: it releases the stalls and calls `shutdown()` again, and a second
SIGINT exits without waiting.

## Regression tests

- `room::ending::shutdown::retried_shutdown_still_joins_a_room_controller_a_cancelled_shutdown_was_joining`
  holds a room controller in `open_output`, drops the first shutdown once it
  logs `shutdown_joining_room_controllers`, and requires the retried shutdown
  to wait while the device is held and to return only after the slot is idle.
  Before the fix it failed with the slot still `RoomCall`.
- `sigint_interrupts_shutdown_while_audio_input_is_parked` and
  `sigint_while_idle_stops_the_manager_before_exiting` (CLI) passed 15 of 15
  stress runs with the CLI retrying shutdown after SIGINT, the case that hung
  once in four before.

## Prevention

A teardown step that awaits a set of task handles must not move them out of
shared state first. Keep each handle registered until it has completed, so a
cancelled waiter leaves the rest for the next one.

