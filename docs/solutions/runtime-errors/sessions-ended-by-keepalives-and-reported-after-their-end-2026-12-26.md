---
title: A Keepalive Ended a Room Member's Session, and an Ended Session Showed Its Contact Online
date: 2026-12-26
category: docs/solutions/runtime-errors/
module: telepathy-core session loop
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "An unsaved room member appears up to 2.8 seconds late"
  - "A contact without a connection keeps showing as online"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/session/idle.rs
  - rust/telepathy-core/src/internal/session/mod.rs
  - rust/telepathy-core/src/internal/directory/mod.rs
  - rust/telepathy-core/src/internal/room/registry.rs
tags: [sessions, keepalive, rooms, session-status, race]
---

# A Keepalive Ended a Room Member's Session, and an Ended Session Showed Its Contact Online

Findings: SESS-09 and SESS-06 of the [backend design audit](../../findings/2026-12-25-backend-design-audit/README.md).

## Problem

A session for a room member who is not a contact carries one room connection and then ends. The idle
loop returned a `bool`, so any handled message counted as that connection. A keepalive that arrived
before the member's offer ended the session, and the member had to be dialed again.

The task that reports where a connection runs was spawned beside its session. It could still tell
the frontend `Connected` after the session had ended or the manager had stopped.

## Solution

- The idle loop returns a `SessionStep`. Routine traffic is `Continue` and never ends a session.
- `RoomRegistry::no_longer_admits` ends a member's session once no room has the member. Without it
  keepalives would hold the session open for good.
- The connection monitor is polled inside its session and ends with it. It reports only a path that
  changed or that the frontend has not heard.
- Every session status is decided and emitted in one directory turn. The turn that drains the
  directory emits `Stopped`, so no status can follow it.

## Pitfalls

- A session that becomes current again has to report an unchanged path, because the frontend heard
  about another session in between. Asking to connect to a connected contact also needs an answer.
- A room dial does not wait for its `Connecting` callback. A test cannot hold one by parking it.
