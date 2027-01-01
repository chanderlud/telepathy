---
title: A Stalled ManagerState::Stopped Callback Pinned Manager Teardown
date: 2026-12-01
category: docs/solutions/runtime-errors/
module: telepathy-core session manager
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "`shutdown()` never returns when the frontend stops answering callbacks during teardown"
  - "`restart_manager()` hangs and the previous endpoint and room controller keep running"
  - "Peers keep seeing the user online after the app asked the backend to shut down"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - session-manager
  - frontend-callbacks
tags: [session-manager, teardown, shutdown, restart, callbacks, manager-state]
---

# A Stalled `ManagerState::Stopped` Callback Pinned Manager Teardown

Finding: [state_lifecycle-1](../../findings/2026-12-01-core-race-hunt/state_lifecycle.md).

## Problem

The manager teardown awaited `callbacks.manager_state(Stopped)` inline as its
first step, before cancelling dials, `reset_sessions()`, the room teardown, the
handle joins and `endpoint.close()`. The early return when shutdown interrupts
`setup_endpoint` awaited `Stopped` the same way, and the retry loop awaited
`Failed`. In Flutter these are calls into Dart, and `shutdown()` usually runs
while the engine is going away, which is exactly when Dart stops answering. The
manager task then never finished: `TelepathyHandle::shutdown()` waited forever on
the manager handle, and `restart_manager()` (which has no timeout) never saw the
new revision applied.

## Fix

> **Superseded (2026-12-18).** `ManagerStates` grew into `FrontendEvents`
> (`engine/frontend_events/mod.rs`): one dispatcher owned by the handle for every
> frontend observation (manager states, call states, session statuses and
> chat), so no task that owns a resource awaits the frontend. The modes and
> guarantees below still hold for manager states; the dispatcher is now spawned
> by its first emission and `shutdown()` flushes it last. See
> [frontend-callbacks-pin-resource-owners](frontend-callbacks-pin-resource-owners-2026-12-18.md).

Every `manager_state` callback now goes through one dispatcher task per manager
(`core/manager_states.rs`, `ManagerStates`), spawned by `start_manager` and fed
by an unbounded channel:

- The dispatcher takes states in emission order, *invokes* each one (calls
  `callbacks.manager_state` and polls the future once, which is when the Flutter
  binding posts the message to Dart), and then parks the unfinished future in a
  `FuturesUnordered`. A callback the frontend never answers therefore blocks
  neither later states nor the manager.
- `Stopped` (teardown and the setup-cancellation return) and `Failed` (retry
  loop) use `emit`: nothing waits for the answer.
- `Active` uses `emit_until(iteration_scope)`: it is abandoned when the
  iteration is superseded or starts its teardown, as before.
- `Starting` uses `emit_and_wait`: `setup_endpoint` awaits the answer inside
  its existing `select!` against `stop_manager`/iteration cancellation, and
  dropping the receiver abandons the callback. Setup still waits for `Starting`
  as before (the `StartingGate` tests rely on that).
- When the manager loop exits, it awaits `flush_invocations()`, so the final
  `Stopped` has been invoked before the manager handle (and `shutdown()`)
  completes. Once the manager task drops its handle, the dispatcher drains its
  queue, lets the deliveries it already started finish or be abandoned, and
  exits.

## What didn't work

Spawning `Stopped`/`Failed` onto a detached task each (the first version of
this fix) freed the teardown but dropped the ordering the inline awaits used to
give. The frontend treats the manager state as a level
(`StateController.setSessionManager` drives the contacts-list status icon and
the restart button), so a late `Stopped` leaves the UI showing a stopped
manager that is running. On the path where a restart interrupts setup, the
detached `Stopped` sat in the spawning worker's LIFO slot while the manager
task invoked the next `Starting` inline without yielding, so the frontend saw
`Starting, Starting, Stopped` every time.

## Prevention

Emit manager states, like every other frontend observation, only through
`FrontendEvents` (formerly `ManagerStates`). Never await a frontend
callback inline in a teardown path, and never spawn one onto its own task:
either one breaks the order the frontend sees or lets the frontend stall the
manager.

## Test coverage

- `race_state_lifecycle_shutdown_does_not_wait_for_stalled_stopped_callback`
- `race_state_lifecycle_restart_manager_is_not_pinned_by_stalled_stopped_callback`
- `race_state_lifecycle_shutdown_interrupting_setup_parks_on_stopped_callback`
- `race_state_lifecycle_restart_invokes_manager_states_in_order_past_stalled_stopped`:
  invocation order `Starting, Active, Stopped, Starting, Active` across a
  restart whose `Stopped` is never answered.
- `race_state_lifecycle_restart_during_setup_invokes_stopped_before_next_starting`:
  invocation order `Starting, Stopped, Starting, Active` when a restart
  interrupts setup. It fails 10/10 against the detached-spawn version.
