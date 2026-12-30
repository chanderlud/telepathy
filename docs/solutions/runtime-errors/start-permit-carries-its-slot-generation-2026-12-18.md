---
title: A Start Permit Must Carry the Call-Slot Generation It Was Issued For
date: 2026-12-18
category: docs/solutions/runtime-errors/
module: telepathy-core session start signal
problem_type: race-condition
component: service_object
severity: medium
symptoms:
  - "After a call the user answered ends, the peer is called back although nobody tapped call"
  - "Log shows a negotiate_outgoing_call after the call ended that no start_call precedes"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - call-slot
  - session
  - accept-prompt
tags: [start-call, notify, permit, call-slot-generation, accept-prompt, concurrency]
---

# A Start Permit Must Carry the Call-Slot Generation It Was Issued For

> **Update, 2026-12-26.** The call slot now holds the prompt, the acceptance, the held call and the
> user's own offer. The types named here are gone and the rules still hold. See
> [answer-lost-while-the-caller-reconnects](answer-lost-while-the-caller-reconnects-2026-12-26.md).

Finding: the stale start permit class behind directory-1, and coverage C7 of the
[fix plan](../../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md).

## Problem

`SessionState::start_call` is a `tokio::sync::Notify` that lives as long as the
session, and `notify_one` stores a permit when nobody is waiting. A public start
that matched the peer's pending offer (`MatchedPendingIncoming`) notified the
session so that an open accept prompt would treat the start as the user's answer.
If the user had already answered the prompt, nothing consumed the permit: the
accepted negotiation was setting up the call, and the idle loop does not poll while
a call runs. The permit outlived the call, and the first idle iteration after the
peer hung up consumed it and dialed the peer again.

This is the shape of [A Hang-Up Permit Must Not Outlive the Call It Was Raised For](end-call-permit-outlives-its-call-2026-12-01.md),
on the other session-scoped `Notify`. The hand-off of a displaced reservation
(directory-1) produced the same symptom by another route, and `room_handshake`
carried a special case that drained a bare permit with `timeout(Duration::ZERO, ..)`
after every room.

## Solution

Bind every start to the call-slot generation it was issued for, as `end_call` does:

- `SessionState::request_start_call(owner)` stores `owner.generation` and then
  notifies. The directory turn that starts a call, and the re-drive of a pending
  outgoing call on a replacement session, use it. Nothing notifies `start_call`
  bare any more.
- Consumers wait on `SessionState::start_call_requested(&call_slot, purpose)`
  instead of `start_call.notified()`. The idle loop passes `StartPermitUse::Dial`
  and honours a permit only while its generation still holds the slot
  `PendingOutgoing`; an open accept prompt passes `StartPermitUse::Accept` and
  honours it while the generation holds the slot pending in either direction.
  Anything else is logged as `stale_start_call_discarded` and dropped.
- `room_handshake` no longer drains start permits. A permit latched while the room
  held the slot names a generation the room's acquisition replaced, so the idle
  loop discards it when it consumes it.

Generations are preserved by `activate_direct_call` and the matched glare paths, so
a start issued while the slot was pending is still honoured once it matched, and
only while that same ownership lasts.

## Why This Works

A permit can no longer carry meaning across calls: the generation of the call it
was meant for never holds the slot pending again, so the first consumer after that
call discards it. Validating on wake covers a start whose notification lands while
the session is busy, without a drain at every long-running branch exit.

## Prevention

- A session-scoped `Notify` is a latch that outlives the operation that raised it.
  If the signal belongs to one call, carry the call-slot generation and validate it
  where the permit is consumed; never notify it bare.
- Regression tests: `race_audit_directory_start_matching_an_answered_prompt_places_no_call_after_hang_up`
  and `start_on_an_idle_slot_acquires_and_notifies_the_session_with_its_generation`
  (a permit whose generation no longer holds the slot is discarded, and discarding
  it does not swallow the next start); `aborted_room_admission_discards_latched_start_call_permit`
  and `concurrent_room_end_immediately_rejoins_without_direct_negotiation`
  (`room/ending/leaving.rs`) inject a bare notification and stay green through the
  consumer's check.
