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
  - "After Ctrl-C the launcher waits 30 seconds for tests that have already stopped"
  - "A second Ctrl-C leaves the Compose services or a pytest worker running"
  - "runner.log holds the exit status and nothing the tests wrote to stderr"
  - "Waiting for the run lock leaves empty run folders behind"
  - "A flake report with another shape fails its job with a traceback"
  - "A file name with a line break adds a line to the job selection output"
  - "run-in-user-namespace.sh started as root unmounts /dev and /sys of the host"
  - "A test that fails only in its teardown keeps no debug.json"
  - "The flake report gives '[gw0] linux -- Python 3.12.3' as the reason of a failure"
  - "The star history of a repository without stars ends with IndexError"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - system-tests/run-privileged.sh
  - system-tests/browser/run.sh
  - system-tests/run-in-user-namespace.sh
  - system-tests/stop-command.sh
  - system-tests/harness/namespace_runner.py
  - system-tests/conftest.py
  - .github/scripts/report_flakes.py
  - .github/scripts/select_jobs.py
  - .github/scripts/star_history.py
tags: [system-tests, bash, traps, signals, ci, github-actions]
---

# Make Test Launchers and Reports Hold Up Under Interruption and Odd Input

Findings MS-TOOLING-13, 15, 18, 19, 24, 30, 31, 33 to 36, 38, 39, 46 and 48 in the [tooling record](../../findings/2026-12-27-mutation-stress-campaign/tooling.md).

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
  launcher walks the process tree. It notes the tree before the signal, with the start
  time of each process, because a process whose parent ends at the signal is no longer
  found below the job. It waits for all of them and kills the ones that are still the same
  process after the grace period.
- Stop every background job that way, also a helper such as `slirp4netns`. A plain
  `wait` for it has no end when the helper is stuck, and the cleanup ignores signals.
- Stop the tests in the cleanup without letting them start. The user-namespace launcher
  opened the gate of its namespace before the signal, and a launcher whose network had
  failed could start the tests it was about to stop.
- Ask both `jobs -rp` and `kill -0` whether a job still runs. Bash can lose the end of a
  job when a trap interrupts the `wait` for it, which a Ctrl-C for the launcher and the
  tests alike does, and lists the job as running from then on. `kill -0` alone finds a job
  that has ended and that bash has not noticed yet, because it is a zombie until then.
- Ignore SIGINT and SIGTERM during the cleanup. Bash ends a script at a signal without a
  trap, so `trap - INT TERM` at the start of the cleanup lets a second Ctrl-C skip the rest.
- A Python signal handler that raises can interrupt any line, also the one that starts the
  command and the one that kills it. Let the handler set a flag, and wait with a short
  timeout in a loop that reads it. Kill the process group even when its leader has stopped,
  because a worker can outlive it.
- Two writers of one log file both append. `write_text` cuts the file, and a handle that was
  opened with `>` then writes behind a gap.
- A launcher whose helper builds a sandbox refuses to start as root. `slirp4netns
  --enable-sandbox` makes only `/` private before it detaches the old root. As root on a
  host with a shared `/dev` or `/sys` that unmounts what the host has mounted below them.
  A test that needs root for its namespaces starts the launcher with `setpriv` as the user.
- A fixture cannot record what fails after it. Its teardown runs before that of the
  fixtures set up before it, and before pytest has a teardown report. A
  `pytest_runtest_teardown` hook wrapper sees the error of the whole teardown, and what it
  raises still fails the test.
- xdist reports a worker that died as plain text that begins with the platform of the
  worker. A summary that wants one line of a failure takes the message of the crash entry,
  and for a report without one the last line of the text.
- A fixture that times out is cancelled. `except Exception` does not see that, because
  CancelledError and pytest's own outcomes derive from BaseException.
- A report step that must never fail its job catches every exception, because a report can
  be cut off or have another shape in more ways than a list of error types names.
- Text from a pull request, such as a file name, is printed on one line. The runner reads a
  printed line that starts with `::` as a command.
- A chart of a list that can be empty draws its frame and its count without the curve, and
  closes the area at the last point it drew.

## Measured

A SIGTERM for `run-privileged.sh` alone ended a run of six room tests after 68 seconds,
when the tests were done. With the change it ends after 16 seconds with status 143, and no
CLI, namespace, forwarding rule, loopback alias or container is left.

`run-in-user-namespace.sh`, started as the user during twelve room CLIs, ends 12 seconds
after a SIGTERM or SIGINT with status 143 or 130. With a runner that is stopped and tests
that ignore SIGTERM it ends after 41 seconds, of which 30 are the grace period. No CLI,
`slirp4netns`, container or state folder is left in any of them.

A SIGINT for the process group of `run-privileged.sh`, with tests that stop at once, left
the launcher waiting for 30 seconds in 2 of 105 runs, and `browser/run.sh` in 2 of 40.
With both checks it did so in none of 160 and none of 100.
