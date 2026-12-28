---
title: Decide What the CLI Does When Nobody Reads Its Output
date: 2026-12-27
category: docs/solutions/runtime-errors/
module: telepathy-cli
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "A CLI whose stdout was closed keeps running calls that nobody can observe"
  - "Memory grows for as long as a call runs while the stdout reader is stalled"
  - "A startup failure with a closed stdout exits with 101"
root_cause: missing_error_handling
resolution_type: code_fix
related_components:
  - rust/telepathy-cli/src/output.rs
  - rust/telepathy-cli/src/callbacks.rs
  - rust/telepathy-cli/src/runner.rs
tags: [cli, stdout, backpressure, broken-pipe, exit-code]
---

# Decide What the CLI Does When Nobody Reads Its Output

Findings MS-TOOLING-04, 06 and 07 in the [tooling record](../../findings/2026-12-27-mutation-stress-campaign/tooling.md). The earlier
[SEC-045](../../findings/2026-12-19-security-audit/SEC-045-cli-stdout-backpressure-bypasses-the-core-chat-b.md)
fix covered chat only.

## Solution

- The writer task ends with the first write that fails and returns the error. The run loop
  selects on it, shuts the manager down as it does for SIGINT and returns the error, so the
  process exits with status 1.
- The core holds back one statistics sample and one video event of a session until the
  frontend answers. A handler that answers after an unbounded send defeats that. Statistics
  and video events now carry an output turn, as chat does, and the next one waits in its
  handler until the line is written.
- Print a startup error with `writeln!` and ignore the result. `println!` panics on a
  closed stdout, and exit code 101 reads as a task limit in the system tests.

## Not changed

Session statuses, call states and command replies still queue without a bound. The core
abandons a peer's older session status when a newer one arrives, so holding one back would
make statuses disappear that frontends and scenarios wait for. A SIGINT also does not end
the wait for a stdout that is open and not read.
