---
title: Make Test Launchers and Reports Hold Up Under Interruption and Odd Input
date: 2026-12-27
category: docs/solutions/workflow-issues/
module: system-tests, CI scripts
problem_type: workflow_issue
component: tooling
severity: low
symptoms:
  - "kill of run-privileged.sh has no effect until the tests are done"
  - "Waiting for the run lock leaves empty run folders behind"
  - "A flake report with another shape fails its job with a traceback"
  - "A file name with a line break adds a line to the job selection output"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - system-tests/run-privileged.sh
  - system-tests/browser/run.sh
  - system-tests/harness/namespace_runner.py
  - .github/scripts/report_flakes.py
  - .github/scripts/select_jobs.py
tags: [system-tests, bash, traps, signals, ci, github-actions]
---

# Make Test Launchers and Reports Hold Up Under Interruption and Odd Input

Findings MS-TOOLING-13, 15, 18, 19 and 24 in the [tooling record](../../findings/2026-12-27-mutation-stress-campaign/tooling.md).

## Solution

- Bash runs a trap only once the foreground command has ended. A launcher that must react
  to a signal starts its command in the background and waits for it with `wait`. In a
  script, a background command ignores SIGINT and SIGQUIT and reads `/dev/null`. A
  subshell that runs `trap - INT QUIT` and takes `<&0` undoes both.
- The cleanup stops the command first. For a command under `sudo`, send the signal to
  `sudo` with `sudo kill`. It passes the signal on.
- Take the lock before creating anything, so that a launcher that finds it held leaves
  nothing behind.
- After an interruption, give the test command a few seconds and then kill its process
  group. A wait that times out must not turn into another error while the command runs on.
- A report step that must never fail its job catches every exception, because a report can
  be cut off or have another shape in more ways than a list of error types names.
- Text from a pull request, such as a file name, is printed on one line. The runner reads a
  printed line that starts with `::` as a command.

## Measured

A SIGTERM for `run-privileged.sh` alone ended a run of six room tests after 68 seconds,
when the tests were done. With the change it ends after 16 seconds with status 143, and no
CLI, namespace, forwarding rule, loopback alias or container is left.
