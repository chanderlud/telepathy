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
  - "SIGINT does not end a CLI whose stdout is open and not read"
root_cause: missing_error_handling
resolution_type: code_fix
related_components:
  - rust/telepathy-cli/src/protocol/output.rs
  - rust/telepathy-cli/src/frontend/hub.rs
  - rust/telepathy-cli/src/runner/mod.rs
tags: [cli, stdout, backpressure, broken-pipe, exit-code]
---

# Decide What the CLI Does When Nobody Reads Its Output

Findings MS-TOOLING-04, 06, 07, 28 and 51 in the [tooling record](../../findings/2026-12-27-mutation-stress-campaign/tooling.md). The earlier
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
- The core also holds back the next session status of a peer, the next state of a room
  member and the fourth accept prompt until the frontend answers. The handler of a status,
  a call state and a prompt queues its line at once and answers when the line is written.
  An output turn would be wrong for these. A line that waits in its handler is passed by
  the events behind it, and a scenario reads the events in order and discards the ones it
  did not wait for.
- Print a startup error with `writeln!` and ignore the result. `println!` panics on a
  closed stdout, and exit code 101 reads as a task limit in the system tests.
- After a shutdown the CLI waits for its reader without a time limit, because a slow reader
  must get every reply. A SIGINT ends that wait with status 1. After two earlier SIGINTs the
  output gets one more second.
- Keep one `ctrl_c()` future across consecutive waits. A new one for each wait misses a
  SIGINT that arrives between them.
- A write to stdout runs on tokio's blocking pool, and dropping the runtime waits for it.
  `main` calls `shutdown_background` when the run failed.

## Not changed

Command replies, manager states and the end of a prompt are still answered at once. A
reply follows the frontend's own command, no peer causes a manager state, and the core
emits one end for each prompt it has given.
