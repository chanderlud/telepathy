---
title: Resource Owners Awaited Frontend Callbacks, So a Stalled Frontend Pinned Calls and Shutdown
date: 2026-12-18
category: docs/solutions/runtime-errors/
module: telepathy-core frontend events
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "shutdown() never returns after a call or a room while the app stops answering callbacks"
  - "After the peer hangs up, the call never ends on one side: no CallEnded, microphone open, every later call fails with CallAlreadyActive"
  - "A chat message the app does not answer freezes the call: hang-up is ignored"
  - "A contact lookup the app never answers holds the manager drain"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - frontend-callbacks
  - call-controller
  - room-controller
  - session-manager
tags: [frontend-callbacks, teardown, shutdown, call-slot, chat, statistics, dispatcher, race-hunt]
---

# Resource Owners Awaited Frontend Callbacks, So a Stalled Frontend Pinned Calls and Shutdown

Findings: session-3, room-media-1, call-video-1 and call-video-2-1 of the
[2026-12-18 network race audit](../../findings/2026-12-18-network-race-audit/README.md)
(group A), plus the `get_contact` risk found in the
[fix plan's](../../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md) review.

## Problem

Tasks that own resources awaited frontend callbacks inline: session workers
(`call_state`, `session_status`), the direct and room call controllers
(`call_state`, `message_received`), the statistics collector (`post`) and the
accept and dial workers (`get_contact`). Teardown joins every one of those
tasks: the manager drain joins session workers, `CallAudio::stop` joins the
collector before the slot is released, and `shutdown()` joins room controllers.
In Flutter each callback is a call into Dart, and Dart stops answering exactly
when the app is closing or an isolate is paused. A single unanswered callback
then held the call slot, the microphone and `shutdown()`.

The December 1 fix for `ManagerState::Stopped`
([manager-stopped-callback-pins-teardown](manager-stopped-callback-pins-teardown-2026-12-01.md))
solved this for manager states only. The audit's four reproductions covered four
sites; the review counted more than fifteen.

## Fix

> **Updated 2026-12-22.** The contact lookup is gone. The core admits peers from its own contact list
> ([details](core-decides-who-may-open-a-session-2026-12-22.md)). A callback that throws no longer
> stops the dispatcher ([details](dart-callback-exception-stops-events-2026-12-22.md)), and a call that
> ends because the frontend stopped answering drops its unanswered chat
> ([details](unanswered-chat-outlives-its-call-2026-12-22.md)). Session writes no longer wait for the
> peer either ([details](peer-that-stops-reading-holds-the-call-2026-12-22.md)).

`ManagerStates` grew into `FrontendEvents` (`internal/frontend_events.rs`),
one dispatcher owned by the handle for every observation: manager states, call
states, session statuses and chat. It keeps the three modes it had: emit, emit
until a token fires, and emit and wait. Each observation is invoked in emission
order (called and polled once), and completion is tracked separately, so a
callback that never completes delays neither later observations nor the task
that emitted it.

- Every call and session observation is emitted without waiting. The one wait
  left is the dial's `session_status(Connecting)`, which tests use as a hold
  point; it is raced against the iteration scope, so it can delay a dial but
  never a drain.
- Room observations other than the terminal `CallEnded` use
  `emit_until(stop_io)`, so one the frontend has not answered by teardown is
  abandoned, as the old race abandoned it.
- `deliver_callback_against_teardown(_with)` is gone. Its suppression is kept by
  a synchronous check: a hang-up that landed during device setup (its stored
  `Notify` permit, consumed by one poll) or a stopped session ends the direct
  call before `Connected` is emitted. Room observations make the same check.
- Statistics are a level. The collector publishes each sample to a `watch`
  slot that one detached forwarder posts, so a parked `post` skips stale samples
  and never holds the collector.
- Chat is bounded. `ChatBacklog` counts the live call's unanswered chat
  deliveries and their bytes (100 messages or four maximum-size frames). Past
  either bound the call ends like a hang-up with `ErrorKind::FrontendUnresponsive`:
  the peer gets `GoodbyeReason::FrontendUnresponsive` ("The other app stopped
  responding"), the local frontend gets `CallEnded("The app stopped responding")`,
  and the event `call_controller_frontend_unresponsive` is logged at error level.
- `shutdown()` flushes invocations as its last step, after
  `join_controllers`. The dispatcher is never aborted: deliveries already
  invoked run until the frontend answers.
- The dispatcher is spawned by its first emission, because the Flutter
  constructor is synchronous and runs without an async runtime.

The Flutter binding holds a per-callback mutex only while it calls the closure
(revised 2026-12-25). Events reach Dart in the order the dispatcher sent them,
and handlers of the same callback can overlap at an `await`. Holding the mutex
until Dart answered let events of other kinds pass a waiting one, see
[last-chat-message-shown-in-the-next-call](last-chat-message-shown-in-the-next-call-2026-12-25.md).
Core does not wait for the answer. A flush proves invocation, never delivery.

One outcome changes. A hang-up that used to race the `Connected` delivery and
end the call silently now reaches the controller loop, whose `biased` select
handles a stream error queued at the same moment first, so that call reports
`CallEnded` with the device error (`remote: false`). A hang-up that lands
before the check still ends the call silently, with no `Connected`.

## What changed for tests

A parked frontend callback no longer holds a controller or a teardown, which is
the point of the fix. Tests that used one as a hold point moved to holds that
still exist in production:

- a device that is slow to open (`OutputOpenGate`) or to close
  (`CallbackCapturingAudioHost::with_input_close_gate`), for a room controller
  before admission and for a call teardown between the controller's exit and the
  slot release;
- a scripted peer that stops reading (`core_integration_test/scripted_peer.rs`),
  so its messages wait in the session's writer, as behind a stalled network.

The mock callbacks in `frontend/stalled_frontend.rs` record a call state on first poll,
which is when the Flutter binding calls Dart.

## Prevention

Emit frontend observations only through `FrontendEvents`. A task that owns a
resource never awaits the frontend. Give the core the data it needs to decide
instead of asking for an answer. Bound anything a remote peer can make the frontend
queue.

## Test coverage

All in `rust/telepathy-core/tests/core_integration_test/`:

- `frontend_events_parked_frontend_holds_no_call_room_or_shutdown` (C1): every
  observation kind parked at once through a call, a room and shutdown.
- `a_stalled_frontend_neither_holds_strangers_nor_keeps_contacts_out` in
  `session/admission.rs`, which replaced the tests for a parked lookup (C2).
- `frontend_events_hang_up_during_device_setup_never_emits_connected` (C3, guard).
- `frontend_events_outgoing_setup_failure_releases_slot_before_call_ended` (C4,
  see [terminal-call-state-before-slot-release](terminal-call-state-before-slot-release-2026-08-05.md)).
- `frontend_events_chat_flood_ends_call_as_frontend_unresponsive` (C5).
- The audit reproductions `race_audit_session_shutdown_waits_for_parked_call_ended_callback`,
  `race_audit_room_media_shutdown_pinned_by_parked_room_call_ended`,
  `race_audit_call_video_parked_statistics_post_pins_call_teardown` and the two
  `race_audit_call_video_parked_message_received_*` tests, with their system
  recreations.
