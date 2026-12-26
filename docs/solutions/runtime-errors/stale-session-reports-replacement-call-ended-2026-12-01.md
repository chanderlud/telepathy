---
title: A Replaced Session Must Not Report the Call Its Replacement Connects
date: 2026-12-01
category: docs/solutions/runtime-errors/
module: telepathy-core session and call lifecycle
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "During a dial collision, the caller briefly sees 'A call is already active' and then Connected"
  - "Log shows outgoing_call_skipped_stale_session followed by session_rearmed_pending_outgoing for the same peer"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - session-collision
  - call-slot
tags: [session-collision, start-call, stale-session, call-ended, concurrency]
---

# A Replaced Session Must Not Report the Call Its Replacement Connects

Finding: [call_negotiation-4](../../findings/2026-12-01-core-race-hunt/call_negotiation.md#call_negotiation-4-suspected-stale-start_call-permit-emits-a-spurious-callendedalready-active-while-the-replacement-connects-the-call).

## Problem

`start_call` acquires the `PendingOutgoing` slot and notifies the session that is
current under the map read lock. If a collision installs a replacement before that
session polls the permit, the replaced session runs `negotiate_outgoing_call`,
`acquire_outgoing_call_slot` returns `StaleSession`, and it emitted
`CallEnded("A call is already active")`. Meanwhile the replacement re-armed the same
pending call (`session_rearmed_pending_outgoing`) and connected it.

## Solution

In the `StaleSession` branch, when the slot is still `PendingOutgoing` for this peer and
the map holds a different (replacement) session for it, log
`outgoing_call_left_to_replacement` and return without a callback. Other stale cases
keep the existing `CallEnded`.

Since 2026-12-23 no stale case reports anything, and the event is
`outgoing_call_skipped_without_slot`. Whoever released the call's slot has reported its end
([rule](accepted-call-ends-during-collision-2026-12-22.md)).

## Prevention

- A session that learns it is no longer current should defer to whichever session owns
  the call slot instead of reporting on the user's behalf.
- Regression test: `race_call_negotiation_stale_session_start_call_reports_spurious_already_active`
  (swaps the map entry to a fresh `SessionState` to reproduce the post-install state).
