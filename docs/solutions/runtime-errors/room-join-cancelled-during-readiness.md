---
title: A cancelled room join leaves before acquiring the call slot
date: 2026-12-18
category: docs/solutions/runtime-errors/
module: telepathy-core room join
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "A room join cancelled during readiness reports CallAlreadyActive"
root_cause: async_timing
resolution_type: code_fix
related_components: [runtime-intent, room-registry, call-slot]
tags: [room-races, join-room, cancellation, runtime-readiness]
---

# A cancelled room join leaves before acquiring the call slot

A room join can be cancelled while the facade waits for manager readiness.
The old facade discarded the readiness result and still entered the room
registry. If another owner already held the call slot, the cancelled request
reported `CallAlreadyActive`.

The shared readiness wait returns `Cancelled` when the operation is
cancelled. Return `Ok(())` before invoking room join in that case or if
cancellation becomes visible just after readiness. The runtime-2 regression
parks manager setup, starts the join, claims the slot with an identity
switch, and cancels the join while it waits.
