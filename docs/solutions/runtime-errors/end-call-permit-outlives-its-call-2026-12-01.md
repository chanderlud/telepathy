---
title: A Hang-Up Permit Must Not Outlive the Call It Was Raised For
date: 2026-12-01
category: docs/solutions/runtime-errors/
module: telepathy-core call slot lifecycle
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "After a double hang-up (peer and user hang up together) the next call from that contact never shows Connected or CallEnded"
  - "end_call on a ringing incoming offer blocks for 5 s, the prompt stays open, and accepting it afterwards connects nothing on the callee"
  - "Log shows end_call_notified_waiting_hello_ack or call_controller_teardown_during_connected right after a new call starts"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - call-slot
  - accept-prompt
  - call-controller
tags: [end-call, notify, permit, call-slot-generation, accept-prompt, concurrency]
---

# A Hang-Up Permit Must Not Outlive the Call It Was Raised For

> Since 2026-12-22 no permit is left. `CallSlot::hang_up` records the hang-up on the slot, under the
> generation it targets, and every consumer waits on `CallSlot::hang_up_requested`. A permit on one session
> was lost when the call moved to another. The rule below still holds, and the slot now enforces it.

Findings: [call_negotiation-1](../../findings/2026-12-01-core-race-hunt/call_negotiation.md#call_negotiation-1-an-end_call-during-the-remote-hangup-teardown-window-latches-a-permit-that-ends-the-next-call-silently),
[call_negotiation-2](../../findings/2026-12-01-core-race-hunt/call_negotiation.md#call_negotiation-2-end_call-while-an-offer-is-ringing-is-ignored-and-then-ends-the-call-the-user-accepts).

## Problem

`SessionState::end_call` is a `tokio::sync::Notify` that lives as long as the session,
and `notify_one` stores a permit when nobody is waiting. `TelepathyHandle::end_call`
notified it whenever the call slot named that peer, so a hang-up that arrived while
nothing was polling it latched a permit that the *next* call on the same session
consumed:

- **Double hang-up.** The peer hangs up; our `call_controller` exits on the `Goodbye`,
  but `call()` is still joining audio, video and statistics with the slot
  `ActiveDirect`. The user presses hang-up in that window. The next outgoing call
  takes `end_call_notified_waiting_hello_ack` right after sending `Hello` (or
  `call_controller` loses the `Connected` delivery to the permit) and ends with no
  `Connected` and no `CallEnded`.
- **Hang-up while ringing.** The accept prompt's `select!` never polled `end_call`, so
  the hang-up did nothing, `end_call` waited out its 5 s release timeout, and the
  latched permit silently ended the call the user accepted next.

The same latch could be raised by `report_stream_error`, which notifies `end_call`
when the call's stream-error channel is already closed (i.e. after the controller has
gone), and by `SessionState::teardown`, which notified it on every session.

## Solution

Bind every hang-up to the call-slot generation it targeted:

- `SessionState::request_end_call(owner)` stores `owner.generation` and then notifies.
  `TelepathyHandle::end_call` uses it for direct calls.
- Direct-call consumers wait on `SessionState::end_call_requested(&call_slot)`
  instead of `end_call.notified()`. It loops over permits and returns only when
  the recorded generation still owns the (non-idle) slot; anything else is logged as
  `stale_end_call_discarded` and dropped. `call_controller` uses it both in its loop
  and, polled once, for the synchronous check that suppresses `Connected` after a
  hang-up during device setup (the earlier `deliver_callback_against_teardown_with`
  race was removed on 2026-12-18, when frontend observations stopped being awaited).
- `SessionState::teardown` no longer notifies `end_call`; teardown is `stop_session`,
  which every consumer already selects on.
- The accept prompt in `negotiate_incoming_call` now polls `end_call_requested`: a
  hang-up on a ringing offer declines it (release the pending generation, close the
  prompt, send `Reject`), so `end_call` returns as soon as the slot is free.

Generations are preserved by `activate_direct_call` and by the matched glare paths,
so a hang-up issued while the call was pending still ends it once it is active.

## Why This Works

A permit can no longer carry meaning across calls: the generation of the call it was
meant for never owns the slot again, so the first consumer of the next call discards
it. Validating on wake (rather than draining once at call start) also covers a
hang-up whose `notify_one` runs late, after the next call has already started.

## Prevention

- Treat a session-scoped `Notify` as a latch that outlives the operation it was
  raised for. If the signal belongs to one call/attempt, carry that operation's token
  (here the call-slot generation) and validate it where the permit is consumed.
- Keep teardown and user intent on separate signals so consumers can tell them apart
  (see [Session Teardown Must Report the End of an Active Call](session-teardown-ends-active-call-silently-2026-12-01.md)).
- Regression tests: `race_call_negotiation_end_call_during_remote_hangup_teardown_ends_next_call_silently`
  and `race_call_negotiation_end_call_during_accept_prompt_ends_accepted_call_silently`.
