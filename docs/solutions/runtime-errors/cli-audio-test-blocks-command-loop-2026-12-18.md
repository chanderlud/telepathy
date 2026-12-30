---
title: The CLI Must Dispatch Audio Loopback in the Background
date: 2026-12-18
category: docs/solutions/runtime-errors/
module: telepathy-cli
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "An active audio test prevents end_call and shutdown from being acknowledged"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - rust/telepathy-cli/src/runner/mod.rs
  - rust/telepathy-cli/src/protocol/events.rs
tags: [cli, audio-test, loopback, concurrency]
---

# The CLI Must Dispatch Audio Loopback in the Background

`audio_test()` waits for the loopback to end. Awaiting it in the sequential
command loop prevents the CLI from processing `end_call`, the command that
normally ends the loopback.

The CLI acquires an owned client read lock, acknowledges dispatch, and moves
the lock into the background operation. `end_call` can take a read lock
concurrently, and `start_manager` still needs the write lock. A separate
`audio_test_result` event reports success or failure with the original
request id. The CLI aborts outstanding audio tests during exit.

`audio_test_acks_dispatch_and_reports_completion` observes the running loopback,
a failed overlapping attempt, and successful completion after `end_call`.
`test_race_audit_end_call_stops_audio_test_and_shutdown_exits` exercises the
command sequence through the system harness.
