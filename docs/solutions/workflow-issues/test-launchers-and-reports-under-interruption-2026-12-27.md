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
  - "A launcher never exits because its tests ignore SIGTERM"
  - "A second Ctrl-C leaves the Compose services or a pytest worker running"
  - "runner.log holds the exit status and nothing the tests wrote to stderr"
  - "Waiting for the run lock leaves empty run folders behind"
  - "A flake report with another shape fails its job with a traceback"
  - "A file name with a line break adds a line to the job selection output"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - system-tests/run-privileged.sh
  - system-tests/browser/run.sh
  - system-tests/run-in-user-namespace.sh
  - system-tests/stop-command.sh
  - system-tests/harness/namespace_runner.py
  - .github/scripts/report_flakes.py
  - .github/scripts/select_jobs.py
tags: [system-tests, bash, traps, signals, ci, github-actions]
---

# Make Test Launchers and Reports Hold Up Under Interruption and Odd Input

Findings MS-TOOLING-13, 15, 18, 19, 24, 30, 31 and 33 to 36 in the [tooling record](../../findings/2026-12-27-mutation-stress-campaign/tooling.md).

## Solution

- Bash runs a trap only once the foreground command has ended. A launcher that must react
  to a signal starts its command in the background and waits for it with `wait`. In a
  script, a background command ignores SIGINT and SIGQUIT and reads `/dev/null`. A
  subshell that runs `trap - INT QUIT` and takes `<&0` undoes both.
- The cleanup stops the command first. For a command under `sudo`, send the signal to
  `sudo` with `sudo kill`. It passes the signal on.
- Take the lock before creating anything, so that a launcher that finds it held leaves
  nothing behind.
- Bound the wait for the command, then kill it with everything below it
  (`stop-command.sh`). A command under `sudo` has no process group of its own, so the
  launcher walks the process tree. Wait for that one job. A launcher can have a second
  background job, such as `slirp4netns`, and a job that has ended is a zombie that
  `kill -0` still finds, so read `jobs -rp` for its pid.
- Ignore SIGINT and SIGTERM during the cleanup. Bash ends a script at a signal without a
  trap, so `trap - INT TERM` at the start of the cleanup lets a second Ctrl-C skip the rest.
- A Python signal handler that raises can interrupt any line, also the one that starts the
  command and the one that kills it. Let the handler set a flag, and wait with a short
  timeout in a loop that reads it. Kill the process group even when its leader has stopped,
  because a worker can outlive it.
- Two writers of one log file both append. `write_text` cuts the file, and a handle that was
  opened with `>` then writes behind a gap.
- A fixture that times out is cancelled. `except Exception` does not see that, because
  CancelledError and pytest's own outcomes derive from BaseException.
- A report step that must never fail its job catches every exception, because a report can
  be cut off or have another shape in more ways than a list of error types names.
- Text from a pull request, such as a file name, is printed on one line. The runner reads a
  printed line that starts with `::` as a command.

## Measured

A SIGTERM for `run-privileged.sh` alone ended a run of six room tests after 68 seconds,
when the tests were done. With the change it ends after 16 seconds with status 143, and no
CLI, namespace, forwarding rule, loopback alias or container is left.
