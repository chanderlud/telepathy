---
title: A Start Right After a Session Ended Was Dropped
date: 2026-12-28
category: docs/solutions/runtime-errors/
module: telepathy-core session manager
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "start_session returns without an error, but nothing dials the contact and no status follows"
  - "A script that reconnects as soon as it hears Inactive stays offline"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/directory/state.rs
  - rust/telepathy-core/src/internal/directory/continuity.rs
  - rust/telepathy-core/src/internal/runtime/manager/iteration.rs
  - rust/telepathy-core/src/internal/session/connect.rs
tags: [session-directory, direct-attempt, dial, reconnect, race]
---

# A Start Right After a Session Ended Was Dropped

Finding: MS-ROOMS-15 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/rooms.md).

## Problem

A direct dial owns an attempt, and a start made during the dial joins that attempt. The worker of a
dial also runs the session, and the manager ended the attempt when it handled the worker's exit. The
frontend hears `Inactive` before that. A start made in between got the ID of the old attempt. The
manager then dropped it, as stale if the exit came first and as part of the running dial if not.

## Solution

The attempt ends when the dial has landed or failed. `DirectoryHandle::begin_dial` ties it to the
marker that the dial already holds until then. A later start gets an attempt of its own. If the old
worker is still running, the manager keeps that start and dials once the worker has exited, as it did
for a contact that was removed and added again.

## Pitfall

What a worker owns should end with the work it stands for. The exit of the worker comes later than
everything the worker has reported.

## Tests

- `contact_removal::a_start_right_after_a_session_ended_dials_again`
- `runtime::manager::iteration::tests::a_start_right_after_a_failed_dial_is_dialed_once_the_worker_exits`
  holds the worker after `Inactive` and lets the real manager loop take the start
