---
title: Session Teardown Must Report the End of an Active Call
date: 2026-12-01
category: docs/solutions/runtime-errors/
module: telepathy-core call slot lifecycle
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "Deleting the contact you are in a call with (stop_session) leaves the call screen up while audio has stopped"
  - "A profile switch (set_identity) or manager restart during a call emits no CallEnded on the local side; the peer sees the call end"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - call-controller
  - session-teardown
tags: [call-ended, stop-session, reset-sessions, teardown, frontend-state]
---

# Session Teardown Must Report the End of an Active Call

Finding: [state_lifecycle-2](../../findings/2026-12-01-core-race-hunt/state_lifecycle.md#state_lifecycle-2-an-active-call-ended-by-reset_sessions-emits-no-callended).

## Problem

`reset_sessions` (driven by `stop_session`, `set_identity`, `restart_manager` and
`shutdown`) calls `SessionState::teardown`, which notified `end_call` and cancelled
`stop_session`. `call_controller` then left through its `end_call` arm (or the
`stop_session` arm) with `CallControllerOutcome::Silent`, the outcome reserved for a
local hang-up where the frontend already knows. `call_handshake` released the slot and
stopped audio but emitted nothing, so the frontend stayed on the call screen
(`lib/main.dart` only leaves it on `CallState_CallEnded`).

Since 2026-12-18 `stop_session` tears down only the removed contact's session
(`DirectoryState::stop_peer`), so it ends a call only with that contact; the
outcome described here still applies to it
([contact-removal-replaced-the-runtime](contact-removal-replaced-the-runtime-2026-12-18.md)).

## Solution

- Teardown no longer raises `end_call` (see [A Hang-Up Permit Must Not Outlive the Call It Was Raised For](end-call-permit-outlives-its-call-2026-12-01.md)),
  so the controller's `end_call` arm means a local hang-up only.
- The `stop_session` arm, and the `Connected` delivery race when `stop_session`
  won it, send a best-effort `Goodbye` and return
  `Notify { message: CALL_END_SESSION_STOPPED, remote: false }` when the session map has no
  replacement for the peer (`session_teardown_outcome`). `call_handshake` then emits
  `CallEnded("The session was stopped", false)` after the slot release, as on every other
  terminal path.
- A call whose session a collision winner replaced used to report no end. Since 2026-12-22 an
  accepted call is held until the caller re-drives the same offer on the replacement, and
  reports one end if that never happens. A call that cannot be held reports its end at once
  ([accepted-call-ends-during-collision](accepted-call-ends-during-collision-2026-12-22.md)). The map
  relation is the discriminator because collision installs publish the replacement before
  tearing the old session down, while `reset_sessions` and `stop_session` remove the entry
  first.

## Why This Works

The frontend's only signal that a call is over is `CallEnded`. Silence is correct only
when the frontend caused the end; a backend teardown now goes through the same
release-then-notify path as a remote hang-up or a stream error.

## Prevention

- Give each terminal cause its own outcome. Do not merge "the user asked" and "the
  backend decided" into one `Silent` branch.
- Regression test: `race_state_lifecycle_stop_session_during_active_call_emits_no_call_ended`.
