---
title: Joined Video Session Teardown Keeps Slots Safe for Reuse
date: 2026-07-25
category: docs/solutions/architecture-patterns/
module: telepathy-core video sessions
problem_type: architecture_pattern
component: tooling
severity: high
applies_when:
  - A peer-scoped session owns transport workers or platform resources
  - Multiple asynchronous paths can terminate the same session
  - A slot may be reused after cancellation
related_components:
  - session-manager
  - flutter-rust-bridge
  - testing-framework
tags: [video-sessions, teardown, cancellation, task-ownership, iroh]
---

# Joined Video Session Teardown Keeps Slots Safe for Reuse

## Context

A video session can finish through local stop, remote control, a timeout, transport failure, or session teardown. Cancellation alone does not release the transport worker or its platform I/O. Reusing the peer slot before that worker joins lets stale work overlap a new session.

## Guidance

An active direct call owns its video slot. A reservation identifies an attempt by its session ID and local generation. Stop requests, startup results, and timeouts apply only while that reservation still matches.

Register the worker under the slot lock before it can run. A supervisor owns its join handle. The first stop transitions the reservation to `Stopping` and cancels the worker. Callers can wait for the join, and dropping a caller leaves the supervisor running. Once the worker exits and releases its I/O, the slot publishes one terminal event and wakes waiters. A new attempt can then reserve the slot.

## Why This Matters

A caller can abandon a stop request at any await. If that request holds the only join handle, subsequent teardown can wait forever for a notification that nobody will send. The supervisor keeps the worker and the terminal transition under the same owner for the whole attempt.

## When to Apply

- A logical slot owns sockets, streams, subprocesses, device handles, or long-lived tasks.
- More than one event can end that work.
- A stale task could act after its slot has been reused.

## Examples

The installation API takes an unstarted worker future. A stale launch is dropped before it can open a stream or start a process. The slot publishes lifecycle events from the transitions that change the reservation, preserving their order for observers. Flutter handles a notification by reading the active video from the current direct call and discards a pending read if the call changes. This also handles delayed notifications from an earlier call to the same peer.

See the worker installation and cancellation tests in [the slot implementation](../../../rust/telepathy-core/src/internal/video.rs) and the real-stream coverage in [the video lifecycle tests](../../../rust/telepathy-core/tests/core_integration_test/video_sessions/lifecycle.rs).

## Related

- [Prepared Identity Switching Requires Runtime Readiness and Token-Owned Commit](prepared-identity-switch-runtime-readiness.md) applies the same ownership principle to a prepared identity operation.
- The generic video-session implementation plan is `docs/plans/2026-07-17-001-refactor-generic-video-sessions-plan.md`.
