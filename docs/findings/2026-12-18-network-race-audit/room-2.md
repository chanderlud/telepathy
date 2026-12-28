# Network race audit — room-2 scope (third wave)

Date: 2026-12-18. Base: `codex/network-race-audit` @ 1accda57 (`master` @ cbbe3e6e plus
the audit so far). Scope: a second pass over
`rust/telepathy-core/src/internal/room/registry.rs`, `room/controller.rs` and
`media/connections.rs` + `media/audio.rs`, on the paths the first wave's
room-media scope did not force. No reproduction is kept on this branch: the one test this pass wrote never reached its assertion, and both candidates below stay suspected. What was ruled out is recorded so the next pass does not repeat it.

| ID | Status | Where | Mechanism (one line) | Test | Attempts failed |
|---|---|---|---|---|---|
| room-2-1 | Confirmed, left as it is (2026-12-27) | `room/controller.rs` `RoomController::drive`, the `RoomMessage::Join` arm's `setup_output` `select!` | while a member's output device opens, the controller polls only the open, `end_sessions` and `operation`, so an input stream error (and a local hang-up) reported in that window is handled only after the open returns | none: the first attempt timed out before its assertion and is not kept | not reproduced |
| room-2-2 | Fixed 2026-12-27 | `room/join.rs` `RoomJoins::join` after `publish`; `internal.rs` `shutdown`; `runtime/manager/iteration.rs` `drain` | a join that publishes between the manager drain's `reset_active()` and `shutdown()`'s `cancel_unpublished()` is reachable by neither, so `join_controllers` waits for a controller nothing stops | — | not forced in the time box |

## room-2-1: an input stream error waits behind a member's output open

**Status:** Suspected. The mechanism is read from the code; the reproduction
did not get far enough to fail on its assertion (see Reproduction).

**Where.** `rust/telepathy-core/src/internal/room/controller.rs`,
`RoomController::drive`, `RoomMessage::Join` arm: the `select!` around
`self.devices.setup_output(...)` has three arms — the open,
`end_sessions.cancelled()` and `operation.cancelled()`. `stream_error_receiver`
is polled only by the main `select!` loop, and `end_call.notified()` likewise.
The input stream's `on_error` (`media/audio.rs` `setup_input`) reports through
`report_stream_error`, which pushes onto `stream_error_sender` and returns.

**Mechanism.** The controller spends the whole per-member device open inside
the `Join` arm. Everything that should end the room during that time — an input
or another peer's output stream error, the local `end_call` — is latched in a
channel or a `Notify` that nothing polls until `open_output` returns. Only
`end_sessions` and `operation` interrupt the open. The input stream is already
open at that point (it was opened before `RoomState` publication), so a
microphone failure in this window is a real terminal condition that the room
defers.

**Trigger.**

1. A and B join a room. B's `Join` reaches A's controller, which calls
   `setup_output(B)`; the harness parks that `open_output` on a gate.
2. A's input stream reports `DeviceNotAvailable` (microphone unplugged,
   device invalidated, Bluetooth headset switching).

**Symptom.** A stays in the room with a dead microphone and no `CallEnded`;
B keeps receiving silence. The room ends only when the output open returns
(on Windows a WASAPI init can take hundreds of milliseconds; a stalled device
indefinitely). A local hang-up issued in the same window is likewise deferred.
Once the open returns, the queued error is handled: `RoomJoin(B)` is
reported first, then the terminal `CallEnded`.

**Reproduction.**
None kept.
No reproduction is kept. A first attempt (gate A's `open_output` for B through the harness
`OutputOpenGate`, then fail A's input stream) never reached its assertion: all 5 attempts of
its first run (`--retries 4`, default profile) ended in nextest's 60 s slow timeout with no
panic. The captured log shows a room controller processing a `Leave`
(`room_connection_cleaned_up`) within a second of the joins and the A-B sessions
re-establishing ten seconds later, so the two-client setup is not parking the controller
where the test assumes. A test that never reaches its assertion is not evidence, so it is
not on the audit branch. The next attempt should start from the `OutputOpenGate` test in
`room/lifecycle.rs`; the assertion it needs is:

    room-2-1: an input stream error must end the room while a member's output open is still pending; observed slot=RoomCall CallEnded_while_parked=false

**Fix direction.** Add `stream_error_receiver.recv()` (and `end_call.notified()`)
as arms of the `setup_output` `select!` in the `Join` arm, answering the
handshake with `RoomJoinAdmission::Aborted` and dropping the half-open helper
the way the two cancellation arms already do. Better: move the per-member
open onto a task the loop can keep polling around, so the main loop never
awaits a device call.

**Validated against a candidate fix.** Not validated: the reproduction did
not fail on its assertion, so no candidate fix was applied.

**Reassessment (2026-12-27).** A hang-up no longer waits, because it cancels `end_sessions` at
once. The microphone error does. The first fix direction would not help: the driver opens the
speaker inside one poll, so no other arm of that `select!` can run. The error is kept and ends the
room as soon as the driver returns, which
`room::lifecycle::a_microphone_that_fails_while_a_speaker_opens_still_ends_the_room` checks. Moving
every device open to its own thread would be needed for more.

## room-2-2 (fixed): a room published between `reset_active` and `cancel_unpublished` pins `shutdown()`

**Where.** `internal.rs` `shutdown` (`stop_manager.cancel()` →
`wait_for_manager_exit()` → `cancel_unpublished()` → `join_controllers()`);
`runtime/manager/iteration.rs` `drain` (`revoke_admission`, drain sessions,
`reset_active()`, join workers, close the directory, exit);
`room/join.rs` `RoomJoins::join` (`stopped` check at entry only) and
`room/registry.rs` `publish` (takes the `pending` entry).

**Mechanism.** `cancel_unpublished` reaches a join only while it is still in
`pending`; `reset_active` reaches it only once it is in `active`. A join whose
controller is parked in `setup_input` when the shutdown starts passes the
`stopped` check, keeps its `pending` entry through the drain (admission
revoked, nothing else), and — if its input open completes after
`reset_active()` ran and before the manager task exits — publishes: the manager
teardown finds no room, `cancel_unpublished` finds no pending entry, and
`join_controllers()` waits for a controller whose only exits
(`end_sessions`, `operation`, `end_call`, input task, stream error) nothing
triggers after shutdown. The first hunt's room_controller-3 fix covers the
pre-publication half of this window only.

**Resolution (2026-12-27).** Shutdown ends the live room after the manager has exited. The window
is wider than described here, because a join can also publish after an earlier lifetime of the
manager has drained, and that has a deterministic test. See
[the write-up](../../solutions/runtime-errors/room-published-between-managers-holds-shutdown-2026-12-27.md).

**Why the audit had no test.** The window is the manager's worker join and directory close,
a few hundred microseconds on an idle client, and nothing observable to the
test changes between `reset_active()` and the manager exit. Stretching it needs
a session worker parked in a frontend callback (the session-3 shape), which
needs a second client in a direct call; that was not built within the time box.

**Fix direction.** Re-check `stop_manager` (or cancel `active` again) after
`wait_for_manager_exit()` and before `join_controllers()`, or let the join
re-check `stopped` after `publish` and abort the generation it just published.

## Investigated and ruled out

- `PendingRoomJoin::publish` after `revoke_admission`: intentional — a manager
  restart revokes admission without ending the caller's join; handshakes abort
  through the dropped `Admission`, the join still publishes and the next
  iteration's reconcile re-dials its members.
- `await_handshake` lost wakeup between `handshake_for_peer` and `pending_for`:
  publication drops the `Admission` (cancelling `completion`) under the same
  `pending` lock it is taken from, and the loop re-checks `active` after the
  wake.
- `audio_output` completion (`output_completion_rx` arm) removing a connection
  while `peer_connections` keeps the id: the handshake still owns the control
  stream and queues a `Leave` that the controller matches and reports; a `Join`
  for a replacement session in between replaces or ignores the stale id.
- `audio_output` `try_send` failing on channel saturation: the per-peer output
  channel is `kanal::unbounded`, so the only failure is the stream's receiver
  being dropped, which the output `on_error` already reports as terminal.
- `DynamicConnection::send` dropping a socket on `send_datagram` error while
  the controller still lists it: a closed connection fails `read_datagram` and
  `read_message` too, so the handshake exits and the `Leave` path removes it.
- Tombstone address recycling (`remove` between `drain_pending` and
  `take_removed`, or a push after the tombstone is dropped): the tombstone
  holds the `Connection`, and a push that lands after `take_removed` is
  retained by the next `send`'s `removed` list; the controller keeps its
  clone alive until its own removal.
- `audio_input` / `audio_output` unbiased `select!` with a ready message and
  `cancel`: at worst a few extra packets before the break; cleanup joins with
  a bound.
- `report_stream_error`'s `end_call.notify_one()` fallback after the controller
  dropped `stream_error_receiver`: `end_call` is per generation, so the
  latched permit cannot end a later room.
- A second `Connected` when the last member leaves and another joins in the
  same generation: delivered because `connections` is empty again; the UI is
  already on the room screen, so not reported.
- Late `end_call` permit stored while the controller is in `setup_output`:
  deferred with the stream error (room-2-1), never lost (`Notify` keeps the
  permit for the main loop).
