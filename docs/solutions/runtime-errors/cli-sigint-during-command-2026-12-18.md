---
title: Keep the CLI Interruptible During Command Execution
date: 2026-12-18
category: docs/solutions/runtime-errors/
module: telepathy-cli
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "SIGINT leaves the CLI running while a command is awaiting the backend"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - rust/telepathy-cli/src/runner/mod.rs
tags: [cli, sigint, shutdown, concurrency]
---

# Keep the CLI Interruptible During Command Execution

Polling `ctrl_c()` alongside the next command only handles SIGINT while the
command loop is idle. After Tokio installs its signal handler, a command
that never returns can leave the process running indefinitely.

Race the signal against the entire loop, including backend shutdown for an
explicit `shutdown` or stdin EOF. On SIGINT the loop future is dropped.
The CLI then releases the armed stalls, stops background audio tests and calls
`shutdown()` (again, if SIGINT interrupted one; see
[cancelled-shutdown-detached-room-controllers](cancelled-shutdown-detached-room-controllers-2026-12-19.md)),
with a second SIGINT exiting at once. Exit stops the dispatcher and drains queued
output.

`sigint_interrupts_shutdown_while_audio_input_is_parked` parks the audio host
during room setup and waits for the manager's `Stopped` event before sending
SIGINT. The process must exit while the shutdown request is still unanswered.
