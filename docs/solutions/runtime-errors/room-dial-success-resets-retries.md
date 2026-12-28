---
title: Room dial retries count failed attempts
date: 2026-12-18
category: docs/solutions/runtime-errors/
module: telepathy-core room dial scheduler
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "A room member with repeated connection drops is eventually never dialed again"
root_cause: async_timing
resolution_type: code_fix
related_components: [room-dial-scheduler, session-manager, room-controller]
tags: [room-races, dial-scheduler, retry-budget, backoff, stale-completion]
---

# Room dial retries count failed attempts

A room dial worker owns the session it establishes and reports completion when
that session ends. Charging every completion exhausted the failure budget for
members who had repeatedly connected. Reconciliation also charged the first
disappearance of a previously connected session, so nine drops could exhaust
the ten-failure cap.

When reconciliation first sees an admitted session, reset the failure count
and advance the attempt ID. This ends accounting for the successful dial and
makes its worker's eventual completion stale. Subsequent reconciliations of
the same live session keep the attempt ID. When the leg drops, keep the
existing reconnect backoff and leave the failure count at zero.

The scheduler tests use injected timestamps. They cover repeated successful
dials, the rising admission edge and a stale exit after the redial starts.

The failure cap itself is gone since 2026-12-27, see [why](room-member-that-joins-late-is-never-dialed-2026-12-27.md). The failure
count still sets the backoff.
