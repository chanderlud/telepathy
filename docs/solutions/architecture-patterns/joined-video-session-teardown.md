---
title: Joined Video Session Teardown Keeps Sessions Safe for Reuse
date: 2026-07-25
last_updated: 2026-11-29
category: docs/solutions/architecture-patterns/
module: telepathy-core video sessions
problem_type: architecture_pattern
component: tooling
severity: high
applies_when:
  - A peer-scoped session owns transport workers or platform resources
  - Multiple asynchronous paths can terminate the same session
  - A session identity or source may be reused after cancellation
related_components:
  - session-manager
  - flutter-rust-bridge
  - testing-framework
tags: [video-sessions, teardown, cancellation, task-ownership, iroh]
---

# Joined Video Session Teardown Keeps Sessions Safe for Reuse

## Context

A video session can finish through local stop, remote control, its startup deadline, transport failure, or call teardown. Cancellation alone does not release the transport worker or its platform I/O. Starting another session for the same source before that worker joins lets stale work overlap new work.

## Guidance

Each peer's `VideoSessions` table holds sessions keyed by session ID, with at most one session per role and source. Both peers can share a display at the same time, because one peer's outgoing share and the other's incoming share are different roles.

Register a worker under the table lock before it can run, and only while its session is still `Starting` and its cancellation token is live. A stopped session's token is cancelled, so a launch from an earlier session can never adopt a reused session ID. A supervisor owns the worker's join handle. The first stop moves the session to `Stopping` and cancels the worker; callers wait for the join, and dropping a caller leaves the supervisor running. Once the worker exits and releases its I/O, the session publishes one terminal event and leaves the table, which frees its role and source.

Startup has one timer. `CallVideo::launch` cancels the worker when the session deadline passes before media starts; workers and adapters wait without their own timeouts. A worker that ends without a local stop request (the receiver closed its window, capture exited, or the deadline expired) reports back so the coordinator sends Stop to the peer.

## Why This Matters

A caller can abandon a stop request at any await. If that request holds the only join handle, later teardown can wait forever. The supervisor keeps the worker and its terminal transition under one owner for the whole session.

## When to Apply

- A logical session owns sockets, streams, subprocesses, device handles, or long-lived tasks.
- More than one event can end that work.
- A stale task could act after its identity or resources have been reused.

## Examples

`VideoSessions::install` takes an unstarted worker future, so a stale launch is dropped before it can open a stream or start a process. Flutter applies lifecycle events directly, keyed by session: non-terminal events add or update a session for the active direct call, and the terminal event removes it.

See the session tests in [the session table tests](../../../rust/telepathy-core/src/internal/video/tests.rs) and the coordinator tests in [the call video tests](../../../rust/telepathy-core/src/internal/core/video_call/tests.rs).

## Related

- [Video Controls Travel in a Stable Envelope](video-control-envelope.md) covers how controls and media streams find their session.
- [Prepared Identity Switching Requires Runtime Readiness and Token-Owned Commit](prepared-identity-switch-runtime-readiness.md) applies the same ownership principle to a prepared identity operation.
- The generic video-session implementation plan is `docs/plans/2026-07-17-001-refactor-generic-video-sessions-plan.md`.
