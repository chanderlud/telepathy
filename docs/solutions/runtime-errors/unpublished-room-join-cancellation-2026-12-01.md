---
title: end_call, shutdown and a dropped future must reach a room join before RoomState is published
date: 2026-12-01
category: docs/solutions/runtime-errors/
module: telepathy-core room controller and join_room
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "Hanging up while a room is still connecting logs `end_call failed to end anything`; the room then connects and the frontend gets `Waiting`"
  - "An aborted or timed-out `join_room` leaves the call slot in `RoomCall` with no room; an immediate retry fails with `CallAlreadyActive`"
  - "`shutdown()` never returns while a room controller is still opening its input device"
  - "A join that was still querying the input device when `shutdown()` ran publishes a room after shutdown returned"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - call-slot
  - room-controller
  - pending-room-admission
  - shutdown
tags: [room-races, join-room, end-call, shutdown, cancellation, drop-guard, call-slot, pending-admission]
---

# end_call, shutdown and a dropped future must reach a room join before RoomState is published

Findings: [room_controller-1, room_controller-2, room_controller-3](../../findings/2026-12-01-core-race-hunt/room_controller.md)
(groups C and D of the [2026-12-01 race hunt](../../findings/2026-12-01-core-race-hunt/README.md)).

## Problem

`join_room_with_operation` claims the `RoomCall` slot, then runs `plan_room_capture`
(a device query), spawns the room controller, waits for the controller to open
its input, and only then publishes `RoomState`. During that window the join was
reachable through exactly one signal: the caller's private `operation` token.

- `end_call` resolved a `RoomCall` owner through `room_state`, which was still
  `None`, so the hang-up did nothing and the join completed (room_controller-1).
- A dropped join future (task abort, caller timeout) fired no signal at all.
  Its controller kept running `setup_input` and held the slot until the input
  open finished (room_controller-2).
- `shutdown` cancels `stop_manager`, which neither the join nor the controller
  watched. The manager teardown found no room to cancel, and shutdown then
  waited forever on a controller that went on to publish a room
  (room_controller-3, post-spawn). If the join had not spawned its controller
  yet, shutdown returned and the join published a room afterwards (pre-spawn).

## Solution

Each join gets its own cancellation token, `join_cancel = operation.child_token()`,
and every pre-publication step plus the controller observes it instead of
`operation`. The controller already treats `operation` as a lifetime teardown
signal, so passing the child token needs no controller change, and cancelling
the caller's operation still cancels the join. The token is reachable from:

- **`end_call`**: `PendingRoomAdmission` stores `join_cancel`, keyed by the exact
  `CallSlotSnapshot` the join owns. `end_call` calls
  `cancel_pending_room_join(owner)` before it looks at `room_state`, and then
  waits for the bounded slot release like every other branch. The order matters:
  the join writes `room_state` before it removes its admission entry, so
  `end_call` always finds one of the two.
- **`shutdown`**: `TelepathyCore::shutdown` cancels `stop_manager` and then the
  pending join (`cancel_any_pending_room_join`). A join that installs its
  admission after that sweep sees `stop_manager` already cancelled right after
  installing, because both sides go through the registry mutex.
- **Drop**: `UnpublishedRoomJoinGuard` cancels the token when the join future is
  dropped before publication. Before the controller is spawned the join owns the
  slot, so the guard also releases it (`CallSlot::end`). After the spawn the
  controller owns teardown, closes its input and releases the slot. The guard is
  disarmed once `RoomState` is published, because `end_call` and the manager
  teardown reach the room through `room_state` from then on.

The registry keeps the join's token in its own slot (`unpublished_join`), apart
from the admission itself. Every manager teardown takes the admission out of the
registry (`cancel_current`), and on a multi-threaded runtime that teardown can
run between `shutdown`'s `stop_manager.cancel()` and its sweep: cancelling the
token wakes the manager task first. When the token lived inside the admission,
the sweep then found nothing, the join published a room after shutdown began,
and `shutdown()` waited on its controller forever. The system test
`test_room_shutdown_during_join_setup_exits` caught this in 2 of 24 CI attempts.
The slot is cleared only when the join publishes or its lease is dropped.

`join_room_with_operation` also yields once after `plan_room_capture` and re-checks
the token. `plan_room_capture` can block the worker on a synchronous device query.
Without a yield, a caller that aborted or timed out the join during the query
had to wait until the join reached `ready_receiver`, by which time the
controller was already spawned and opening the input device.

## Why This Works

Every holder of the `RoomCall` slot now has a teardown handle that the public
API can reach. Before publication it is the token in the admission registry;
after publication it is `RoomState`. The handoff between the two happens with
no await in between. The admission registry already keys on the exact slot
snapshot, so a stale `end_call` cannot cancel a newer join.

## Behavior Change

- Hanging up a room that is still connecting now cancels it. The slot is
  released, no `Waiting` is delivered and no room is published. The hang-up is
  silent, like any user hang-up: no `CallEnded` callback.
- `end_call` can wait up to `END_CALL_SLOT_RELEASE_TIMEOUT` (5 s) while the
  cancelled join finishes a blocking device query.
- A join cancelled by shutdown returns `Ok(())`, the same as a join whose
  `operation` was cancelled.
- Other room members may briefly see the member join and then leave. While
  the join is pending, its admission accepts the handshakes that members
  already in the room keep dialing; cancelling the join drops those
  connections, so the members get `RoomJoin` followed by `RoomLeave`. The
  member who hung up never enters the room.

## Prevention

- Any task that owns the call slot must be reachable by `end_call` and
  `shutdown` for its whole lifetime. A handle published "later" leaves a gap.
- Futures that own resources need a drop guard, not only cancellation-token
  branches; a dropped future runs none of its `select!` arms.
- Regression tests in `tests/core_integration_test/room/join/dropped_during_setup.rs`:
  `race_room_controller_end_call_during_pre_publication_join_is_dropped`,
  `race_room_controller_dropped_pre_spawn_join_leaks_room_call_slot`,
  `race_room_controller_shutdown_never_returns_while_join_controller_is_in_setup`,
  `race_room_controller_shutdown_during_pre_spawn_join_publishes_no_room`.
- Unit test `unpublished_join_stays_cancellable_after_manager_teardown_takes_admission`
  in `src/engine/room/registry/tests.rs` pins the registry invariant behind the CI race.
- System tests in `system-tests/tests/rooms/test_join_setup.py` force the same windows
  over real networking with CLI audio-device stalls:
  `test_room_end_call_during_join_setup_leaves_room`,
  `test_room_shutdown_during_join_setup_exits`,
  `test_room_cancelled_join_releases_slot_for_retry`.

## Related Issues

- [Pending Room Admission Registry Closes the Cold-Join Authorization Window](pending-room-admission-registry-2026-07-28.md)
- [Terminal Call States Must Follow Slot Release](terminal-call-state-before-slot-release-2026-08-05.md)
