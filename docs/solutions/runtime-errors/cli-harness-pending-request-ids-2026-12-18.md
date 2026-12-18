---
title: Keep One Pending Sender per CLI Request ID
date: 2026-12-18
category: docs/solutions/runtime-errors/
module: system-tests
problem_type: runtime_error
component: testing_framework
severity: medium
symptoms:
  - "Two sends with the same request id leave the earlier caller waiting indefinitely"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - system-tests/harness/process.py
tags: [cli, system-tests, request-id, cancellation, concurrency]
---

# Keep One Pending Sender per CLI Request ID

Overwriting the reply future for an in-flight id orphans its original sender.
A cancelled send can also leave its future registered after its caller goes
away.

`CliProcess.send()` rejects a pending id before writing anything to stdin.
Each sender owns its entry until its `finally` block. Cancellation releases
the id locally while the original command may still run. Use fresh ids while
an earlier command can still reply.

`test_pending_request_id_is_rejected` checks that the duplicate never reaches
the CLI and the original receives its reply. `test_cancelled_sender_frees_its_request_id`
cancels the first sender, observes its late reply drain, and reuses the id.
