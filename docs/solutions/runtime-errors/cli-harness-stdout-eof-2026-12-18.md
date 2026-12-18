---
title: Finish CLI Harness Requests and Events at Stdout EOF
date: 2026-12-18
category: docs/solutions/runtime-errors/
module: system-tests
problem_type: runtime_error
component: testing_framework
severity: medium
symptoms:
  - "A CLI exit leaves an unanswered send pending"
  - "An event written before exit is unobservable"
  - "Process teardown discards the buffered tail of stdout"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - system-tests/harness/process.py
  - system-tests/pytest.ini
tags: [cli, system-tests, stdout, eof, process-lifecycle]
---

# Finish CLI Harness Requests and Events at Stdout EOF

The process exit status can arrive while stdout still has buffered replies
and events. Cancelling the reader at teardown throws that output away.
Leaving unanswered reply futures pending at EOF makes test helpers hang.

The stdout reader processes the final lines, fails unresolved senders at
EOF, and places an end marker behind queued events. Process wait and
teardown await the reader. A pytest signal timeout bounds each attempt even
if a fixture hangs for another reason.

`test_race_audit_command_unanswered_when_cli_exits_settles` covers unanswered
sends. `test_race_audit_events_emitted_before_exit_stay_observable` covers
post-exit event matching, and `test_terminate_keeps_trailing_stdout` forces
the reader to run after process exit and checks the final reply.
