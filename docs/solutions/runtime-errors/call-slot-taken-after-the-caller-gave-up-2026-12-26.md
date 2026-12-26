---
title: The Call Slot Stayed Taken After a Caller Gave Up During a Connection Change
date: 2026-12-26
category: docs/solutions/runtime-errors/
module: telepathy-core call slot
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "Nothing is on screen, but calls to other contacts fail and callers hear that the user is busy"
  - "The caller gave up while its connection was being replaced"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/call/slot.rs
  - rust/telepathy-core/src/internal/directory/continuity.rs
  - rust/telepathy-core/src/internal/frontend_events.rs
tags: [call-slot, offers, prompts, deadline, frontend-events]
---

# The Call Slot Stayed Taken After a Caller Gave Up During a Connection Change

Findings: CALL-01, CALL-03, CALL-06, CALL-07 and CALL-10 of the [backend design audit](../../findings/2026-12-25-backend-design-audit/README.md).

## Problem

A ringing call held the slot without recording which offer it rang for or when that offer ran
out. Only the negotiation that opened the prompt could end it. When the caller's own dial replaced
the session, that negotiation left and expected the caller to send the offer again. A caller that
gave up never did, and nobody owned the slot any more.

Eleven places reported the end of a call, each with its own copy of the rule for staying silent.
The event was queued after the slot was free, so a call that connected at once could be heard
before the end of the one before it.

## Solution

- A ringing call records its offer. The offer's deadline and its withdrawal end the call,
  whichever session handles the prompt, and also when none does.
- `CallSlot::end` is the one way to end a call. It frees the slot and queues the event under the
  same lock, and stays silent after a hang-up.
- An active call is ended only by its controller, after its audio and video have stopped. A room
  reports its end after its statistics have stopped.
- An audio test holds the slot through a lease that frees it when dropped.
- The slot's methods cannot fail. A panic while the slot is locked leaves it consistent, so the
  lock is taken over in place of returning an error from every later call.

## Pitfalls

- Queueing an event never waits and never calls back into the slot. Anything that can wait, or that
  calls into the browser, has to happen after the lock is released.
- Call `CallSlot::end` last. A frontend that hears the end can start the next call at once.
