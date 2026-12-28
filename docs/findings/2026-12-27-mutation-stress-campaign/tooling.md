---
title: Mutation and stress campaign, tooling
date: 2026-12-27
module: telepathy-cli, system-tests, CI scripts
tags: [mutation-testing, fuzzing, cli, ndjson, system-tests, harness, ci, launchers]
problem_type: runtime-error
---

# Mutation and stress campaign: tooling

Scope: `rust/telepathy-cli`, `system-tests/`, `.github/scripts/`, `.github/workflows/`,
`scripts/`, `web/`, `rust_builder/` and the hand-written code under `android/`, `ios/`,
`linux/`, `macos/` and `windows/`, at `a485f97b`.

The machine is Linux. It blocks user namespaces, so the system tests ran through
`system-tests/run-privileged.sh` and `run-in-user-namespace.sh` was only read. Its Python
half, `harness/namespace_runner.py`, ran in unit tests with real processes. Nothing for
Android, iOS, macOS or Windows was built or run.

## Findings

| ID | Kind | Severity | Where | Summary | Status |
|---|---|---|---|---|---|
| MS-TOOLING-01 | Bug | Medium | `telepathy-cli` `commands.rs` | A command written with `"args": {}`, as `docs/CLI.md` shows it, is refused | Fixed |
| MS-TOOLING-02 | Bug | Medium | `telepathy-cli` `runner.rs` | One line that is not UTF-8 ends the CLI with status 0 and drops the commands behind it | Fixed |
| MS-TOOLING-03 | Bug | Low | `telepathy-cli` `runner.rs` | A line of any length is kept in memory | Fixed |
| MS-TOOLING-04 | Bug | Low | `telepathy-cli` `main.rs` | A startup failure with a closed stdout exits with 101 | Fixed |
| MS-TOOLING-05 | Bug | Low | `telepathy-cli` `commands.rs` | A level such as `1e39` is read as infinity and passed to the core | Fixed |
| MS-TOOLING-06 | Bug | Medium | `telepathy-cli` `output.rs` | A CLI whose stdout is closed keeps running | Fixed |
| MS-TOOLING-07 | Bug | Low | `telepathy-cli` `callbacks.rs` | Statistics and video events queue without a bound behind a stalled stdout | Fixed |
| MS-TOOLING-08 | Missing test | - | `harness/scenario.py` | The scenario runner is tested almost only by scenarios that pass | Improved |
| MS-TOOLING-09 | Bug | Medium | `harness/scenario.py` | `expect_absent` misses an event that was read before the step looked | Fixed |
| MS-TOOLING-10 | Bug | Low | `harness/scenario.py` | `expect_ack` of a plain send step does not resolve variables | Fixed |
| MS-TOOLING-11 | Bug | Medium | `harness/scenario.py` | A scenario with a misspelled key, or without steps, passes | Fixed |
| MS-TOOLING-12 | Missing test | - | `report_flakes.py` | The flake report has no test | Added |
| MS-TOOLING-13 | Bug | Low | `report_flakes.py` | A report of another shape fails the job the script promises not to fail | Fixed |
| MS-TOOLING-14 | Weak test | - | `test_select_jobs.py` | Job and build names are compared with the script's own constants | Improved |
| MS-TOOLING-15 | Security | Low | `select_jobs.py` | A file name with a line break prints a line of its own, which the runner reads as a command | Fixed |
| MS-TOOLING-16 | Weak test | - | `test_package_release.py` | Packages made from the wrong build pass | Improved |
| MS-TOOLING-17 | Missing test | - | `harness/topology.py` | A topology that applies no network profile, or removes nothing, passes the suite | Added |
| MS-TOOLING-18 | Bug | Low | the three launchers | A launcher that finds the lock held leaves two empty folders behind | Fixed |
| MS-TOOLING-19 | Bug | Medium | `run-privileged.sh`, `browser/run.sh` | A signal for the launcher alone does nothing until the tests are done | Fixed |
| MS-TOOLING-20 | Weak test | - | `telepathy-cli` tests | 29 mutants of the CLI survive its Rust tests | Improved |
| MS-TOOLING-21 | Bug | Low | `telepathy-cli` `main.rs` | `--bind-address` adds to `TELEPATHY_BIND_ADDRESSES` instead of replacing it | Fixed |
| MS-TOOLING-22 | Weak test | - | `test_discovery.py` | A probe that takes a server error or its own query as ready passes | Improved |
| MS-TOOLING-23 | Missing test | - | `harness/namespace_runner.py` | The command runner, the exit status and the identity check have no test | Added |
| MS-TOOLING-24 | Bug | Medium | `harness/namespace_runner.py` | Tests that take over five seconds to stop outlive an interrupted runner | Fixed |
| MS-TOOLING-25 | Bug | Low | `web/build_web.sh` | No interpreter line and no errexit | Fixed |
| MS-TOOLING-26 | Bug | Low | `web/fetch_fallback_fonts.sh` | A missing `flutter` is reported as a changed font version | Fixed |
| MS-TOOLING-27 | Missing test | - | `system-tests/conftest.py` | The run summary that the flake report reads has no test | Added |
| MS-TOOLING-28 | Bug | Low | `telepathy-cli` `runner.rs` | SIGINT does not end a CLI that waits to write to a stdout nobody reads | Open |
| MS-TOOLING-29 | Bug | Low | core `media/controls.rs` | The core takes a level that is not finite | Open, for the audio or rooms area |
| MS-TOOLING-30 | Bug | Low | fixtures in `test_scenarios.py` | A setup that ends by timeout writes no setup artifacts | Suspected, open |
| MS-TOOLING-31 | Bug | Low | `run-in-user-namespace.sh` | `runner.log` is written through two handles | Suspected, open |

Solution notes:
[command lines](../../solutions/runtime-errors/cli-command-lines-read-the-wrong-way-2026-12-27.md) (01, 02, 03, 05, 21),
[output nobody reads](../../solutions/runtime-errors/cli-output-nobody-reads-2026-12-27.md) (04, 06, 07),
[scenarios](../../solutions/conventions/system-test-scenarios-that-cannot-pass-by-accident-2026-12-27.md) (08 to 11, 17) and
[launchers and reports](../../solutions/workflow-issues/test-launchers-and-reports-under-interruption-2026-12-27.md) (13, 15, 18, 19, 24).

## Baseline

At `a485f97b`, nextest retries off.

| Suite | Command | Result |
|---|---|---|
| CLI | `cargo nextest run -p telepathy-cli -j 4 --retries 0 -E 'not kind(=bench)'` | 31 passed |
| CI scripts | `python3 .github/scripts/test_{action_pins,package_release,select_jobs}.py` | 1, 6 and 12 passed |
| Harness, without namespaces | `pytest tests/test_{discovery,namespace_runner,normalization,ordering,scenario,topology}.py` with `SYSTEM_TEST_WORKERS=0` | 40 passed, 2 skipped |
| System tests | `SYSTEM_TEST_WORKERS=4 system-tests/run-privileged.sh … pytest system-tests/tests --test-iterations 1` | 124 passed, 3 skipped in 158 s |

The system-test baseline ran after the first five CLI fixes, with the binary built from them.
The three skips are the tests of the privileged launcher, which do not run as root.

## Mutation results

Rust was mutated with cargo-mutants 27.1.0 and nextest, one file at a time, against the
crate's unit and integration tests. Python was mutated with a small AST script (`pymut.py`:
comparisons, boolean operators, constants, strings, return values, removed calls and
raises, forced conditions) against the tests named in the row. Shell was mutated by deleting
each line (`shmut.py`). "Before" is `a485f97b`. "After" is the branch.

The counts are generated, caught, missed, timed out and unviable. A timeout counts as
caught: the mutant made a test hang. For the CLI that is 159 mutants with 29 missed before, and
190 with 6 missed after, of which the later tests kill three.

| File | Tests | Before | After | Survivors after |
|---|---|---|---|---|
| `telepathy-cli/src/main.rs` | CLI | 36: 32, 1, 0, 3 | 37: 34, 0, 0, 3 | none |
| `src/commands.rs` | CLI | 3: 3, 0, 0, 0 | 8: 7, 0, 0, 1 | none |
| `src/input.rs` (new) | CLI | - | 22: 14, 3, 4, 1 | Three, on the limit and on the retry of an interrupted read. Tests added after the run kill them: each was applied by hand and failed a test |
| `src/output.rs` | CLI | 4: 0, 0, 0, 4 | 4: 0, 0, 0, 4 | No mutant compiles. The closed-stdout and stalled-output tests run it |
| `src/callbacks.rs` | CLI | 3: 0, 1, 0, 2 | 5: 2, 0, 0, 3 | none |
| `src/events.rs` | CLI | 1: 0, 0, 0, 1 | 1: 0, 0, 0, 1 | No mutant compiles |
| `src/stalls.rs` | CLI | 32: 14, 5, 7, 6 | 32: 20, 0, 6, 6 | none |
| `src/test_audio.rs` | CLI | 22: 9, 12, 0, 1 | 22: 18, 1, 2, 1 | One, equivalent: `>` to `>=` adds a sleep of zero for an empty frame |
| `src/runner.rs` | CLI | 58: 14, 10, 0, 34 | 59: 23, 2, 0, 34 | Two. Equivalent: `||` to `&&` in the reader thread only delays its end by one read, because the dispatcher stops listening after the first error. The other makes `accept_call` always report a closed prompt, which needs a real incoming call and fails in the system tests |
| `.github/scripts/select_jobs.py` | `test_select_jobs.py` | 196: 149, 47, 0, 0 | 199: 191, 8, 0, 0 | Eight, equivalent or cosmetic: three help texts, the reason "full run", a separator, the 30 s timeout, `frozen=True` and the `__main__` guard |
| `.github/scripts/report_flakes.py` | `test_report_flakes.py` | no test | 217: 190, 27, 0, 0 | 27. Equivalent: the `__main__` guard, `None` for exit status 0, blank lines of the summary, the attempts of a failed test, which are not printed. Weak: a missing report followed by another one, the `error` and `rerunError` tags, a test name with a backtick, two missing reports |
| `.github/scripts/package_release.sh` | `test_package_release.py` | 61: 52, 9, 0, 0 | 61: 58, 3, 0, 0 | Three lines that only print. The run added seven swaps of two builds to the deleted lines |
| `system-tests/harness/scenario.py` | `test_scenario.py` | 250: 96, 154, 0, 0 | 383: 350, 33, 0, 0 | 33: default timeouts, `load`, return values nobody reads, type annotations, the check after an event that the wait already made |
| `harness/discovery.py` | `test_discovery.py` | 60: 17, 35, 8, 0 | 60: 32, 19, 9, 0 | 19: eight `frozen` and `slots` flags and two `None` for `False` are equivalent. The rest closes sockets or sets how long the loop sleeps |
| `harness/namespace_runner.py` | `test_namespace_runner.py` | 438: 156, 282, 0, 0 | 440: 186, 252, 2, 0 | 252, most in `_read_context`, `_artifact_root`, `_capture_artifacts`, `_run_system_tests` and `main`, which only run under the user-namespace launcher |
| `harness/topology.py` | `test_topology.py` | 347: 101, 246, 0, 0 | 347: 103, 244, 0, 0 | The unit tests replace the commands, so removing one passes. The privileged suite runs them. See MS-TOOLING-17 |
| `harness/process.py` | `test_cli_process.py`, `test_normalization.py` | not run | 368: 173, 187, 8, 0 | 187, open. `crash` and `restart` run only in the privileged suite, `terminate` and `kill_now` cover for each other, and the discovery flags are only passed in namespaces |
| `system-tests/conftest.py` | `test_ordering.py`, `test_normalization.py` | 366: 49, 317, 0, 0 | 366: 121, 245, 0, 0 | 245: pytest hooks and fixtures, which run in every system test and which a unit test cannot call |
| `system-tests/run-privileged.sh` | the launcher tests | not run | 73: 32, 28, 0, 13 | 28. Nine are the checks before the run (root, a missing tool, Compose, sudo), which no test starts. Others are covered by the runs under MS-TOOLING-19 or are equivalent in the tests (`set +e`, resetting the traps) |
| `system-tests/browser/run.sh` | the launcher tests | not run | 44: 23, 15, 0, 6 | 15, of the same kinds |

Not mutated: `install_rust_deps.sh`, `scripts/build-linux-installers.sh`, the two `web/`
scripts and `run_build_tool.sh` were probed with stand-in tools instead, see
[Shell scripts under hostile input](#shell-scripts-under-hostile-input).
`up.sh`, `down.sh`, `capture-discovery-logs.sh`, `build.sh`, `relay/gen-certs.sh`,
`relay/certgen`, `wait-for-discovery.py` and the Compose and server configurations run in
every system-test run and were read. `smoke_web.py`, `star_history.py`,
`run-in-user-namespace.sh`, the browser tests, the PowerShell and macOS scripts and all
platform code could not run here.

The first run of `conftest.py` was void. One of its mutants set the mode of the shared
artifact folder to 0, and every later mutant failed for that reason. The run was repeated
with a folder that is reset before each mutant.

Mutants against the privileged suite were made by hand: three broken scenarios and three
changes to `topology.py`, see [Does the harness notice a failure?](#does-the-harness-notice-a-failure).

## The CLI

### MS-TOOLING-01: `"args": {}` on a command without arguments

**Mechanism.** `Command` is an adjacently tagged enum. Serde reads a command without
arguments as a unit variant, and a unit variant takes no content or `null`, but no object.
`docs/CLI.md` says that `args` "may be `{}` or may be omitted" and writes
`{"id":"1","cmd":"start_manager","args":{}}` in its own example. The system-test harness
hides the difference: `_normalize_command_payload` removes an empty `args` from the
commands it knows to be unit commands.

**Trigger.** Any of the eight commands without arguments, sent with `"args": {}`.

**Reproduction.** `a_command_without_arguments_takes_an_empty_args_object` failed with
`invalid command: invalid type: map, expected unit variant Command::ListDevices`.

**Fix.** `623ebc21`. `Envelope::from_json` reads the line again without an empty `args`
when the first reading fails. A command that needs arguments still names the missing one.

### MS-TOOLING-02: a line that is not UTF-8

**Mechanism.** The reader used `BufRead::lines`, which returns an error for a line that is
not UTF-8. The CLI treated it as a failed stdin: it printed `stdin read error`, shut down
and exited with status 0.

**Trigger.** One byte, for example a Latin-1 "é" in a contact name.

**Reproduction.** `a_line_that_is_not_utf8_is_refused_and_the_next_command_runs` failed
with "CLI stdout closed while waiting for the reply after the bad line".

**Fix.** `49e688bc`. `input::read_line` reads bytes. A line that is not UTF-8 gets an
`error` event and the next line is read.

### MS-TOOLING-03: a line of any length

**Mechanism.** The same reader kept a whole line in memory before parsing it.

**Measured.** 256 MiB without a line ending raised the resident memory from 22 MB to
284 MB.

**Reproduction.** `a_line_over_the_length_limit_is_refused_without_being_kept` sends a
192 MiB line and reads the peak memory of the process. It failed on the missing error.

**Fix.** `06e689e6`. Lines over 16 MiB are dropped up to their ending and answered with an
`error` event. The largest `send_chat` the core accepts is below 11 MiB as a line.

**Not changed.** The reader thread still queues lines without a bound while a command runs.
Each is at most 16 MiB and the frontend decides how many it sends.

### MS-TOOLING-04: exit code 101 for a startup failure

**Mechanism.** The startup error was printed with `println!`, which panics when stdout is
closed.

**Reproduction.** `startup_failure_with_a_closed_stdout_exits_with_the_failure_code`
got 101 instead of 1.

**Fix.** `b005430f`.

### MS-TOOLING-05: a level beyond `f32`

**Mechanism.** Serde reads `1e39` into an `f32` as infinity. `set_input_volume_db`,
`set_output_volume_db` and `set_rms_threshold_db` were acknowledged with it. In the core,
`set_output_volume` adds the difference to the old level to every peer volume. After an
infinite level, the next finite one leaves NaN in each of them. That last step was read in
`media/controls.rs` and not run. See MS-TOOLING-29.

**Reproduction.** `a_level_beyond_f32_is_refused_instead_of_read_as_infinity` failed with
`SetInputVolumeDb { value: inf }`.

**Fix.** `bbf9321d`. The three fields refuse a value that is not finite, with a failed ack.

### MS-TOOLING-06: a closed stdout

Kimi's candidate BC2. Confirmed.

**Mechanism.** The writer ignored the result of every write. After the reader closed the
pipe, the CLI kept taking commands and running calls, and acknowledged them into nothing.

**Reproduction.** `closed_stdout_ends_the_cli_while_stdin_stays_open` closes the read end
after `ready` and sends one command. The CLI was still running ten seconds later.

**Fix.** `90b385f9`. The writer ends with the first failed write. The run loop then stops as
for SIGINT, shuts the manager down and exits with status 1.

### MS-TOOLING-07: events behind a stalled stdout

Kimi's candidate BC1. Confirmed for statistics and video events, and left as it is for the
rest.

**Mechanism.** The core keeps one statistics sample and one video event of a session until
the frontend answers (`frontend_events.rs`, `statistics` and `video`). The CLI answered at
once and put the line in an unbounded queue, as it did for chat before SEC-045.

**Measured.** With stdout unread, 200,000 `list_devices` commands raised the resident memory
from 22 MB to 281 MB. Statistics are emitted for as long as a call runs.

**Reproduction.** `stalled_output_holds_back_statistics` and
`stalled_output_holds_back_video_events` failed with "the core was told that events nobody
has read were delivered".

**Fix.** `eb0d5b72`. Both kinds carry an output turn, as chat does.

**Not changed.** Session statuses, call states, prompts and command replies still queue.
The core abandons a peer's older unanswered session status when a newer one arrives, so a
status that waited for its turn could disappear, and frontends and scenarios wait for
single statuses. Command replies follow the frontend's own commands.

### MS-TOOLING-21: `--bind-address` and `TELEPATHY_BIND_ADDRESSES`

**Mechanism.** `docs/CLI.md` says that a flag wins over its environment variable. The flag
added its address to the list from the environment.

**Reproduction.** `bind_address_flags_replace_the_addresses_of_the_environment` got
`["127.0.0.1", "10.0.0.7", "::1", "192.0.2.7"]` instead of the two addresses of the flags.

**Fix.** `cb4f7a29`.

### MS-TOOLING-28: SIGINT while the output is not read (open)

With stdout open and unread, a `shutdown` is acknowledged into the queue and the process
then waits for the writer. The run loop has ended by then, so nothing polls SIGINT, and
tokio's handler has replaced the default action. The process ends only when its output is
read, or on SIGTERM. Measured with the probe `cli_probe2.py` at `a485f97b`: still running
after `shutdown`, two SIGINTs and a closed stdin, and exit status 0 once the 60 MB were
read.

It is open because the fix reaches into how the runtime is shut down: a write to stdout runs
on tokio's blocking pool, and dropping the runtime waits for it. The system-test harness
reads stdout until the end and stops a CLI with SIGTERM, so it does not depend on this.

### MS-TOOLING-29: the core takes a level that is not finite (open, another area)

`TelepathyHandle::set_input_volume`, `set_rms_threshold` and `set_output_volume` take any
`f32`. The CLI no longer passes one on, and the app's sliders cannot produce one. The check
belongs in the core, which is outside this area.

## The harness

### MS-TOOLING-09: `expect_absent` looked too late

**Mechanism.** The window of an absence check began at the number of output lines read when
the step got to it. A step that waits for an event and then forbids another one started its
window after everything that was read together with the awaited event. A step of its own
started after everything read since the previous step. `call_end_while_ringing_then_call`
has two such steps: "stay connected" could pass with a `CallEnded` that arrived right
behind `Connected`.

**Reproduction.** `test_expect_absent_after_an_event_ignores_what_came_before_it` and
`test_expect_absent_step_covers_everything_since_the_last_awaited_event` did not raise.

**Fix.** `9a59e915`. The runner keeps, per actor, how much output the scenario has dealt
with: the lines before its last command, and those up to the last event it waited for. The
window begins there.

### MS-TOOLING-10: variables in `expect_ack`

A concurrent step resolved `${name}` in its expected ack and a plain send step compared
the placeholder. No scenario uses one there today. Fixed in `1f2a421b`.

### MS-TOOLING-11: a scenario that checks nothing passes

**Mechanism.** The runner read the keys it knew and skipped the rest. `expect_evnt`, a
step with only an actor, `stpes` for `steps`, and a send without `expect_ack` all ran to
the end without an error. The last one accepts a failed ack.

**Reproduction.** `test_scenario_with_a_part_the_runner_would_skip_fails` had 14 such
scenarios when the fix was written, and the old runner refused none of them. It has 24
now, each with the problem the runner must name.

**Fix.** `1020bad7`. `ScenarioRunner.check` runs before the first step. All 19 scenarios in
the repository pass it. Keys that start with `x-` stay allowed, because two scenarios keep
YAML anchors there.

### MS-TOOLING-18 and 19: the launchers

**18.** The launchers made their run folder and their state folder before they took the
lock. A caller that waits for the lock by starting the launcher again left two empty folders
per attempt. Fixed in `d270b63b`.

**19.** `run-privileged.sh` and `browser/run.sh` ran the tests in the foreground. Bash
delays a trap until the foreground command ends, so a SIGTERM or SIGINT for the launcher
alone was ignored until the tests were done. Fixed in `e322f77d`: the tests run in the
background, the launcher waits with `wait`, and its cleanup stops them first.

Measured on a run of six room tests with six CLIs in namespaces:

| Signal | To | Before | After |
|---|---|---|---|
| SIGTERM | the launcher alone | exit 143 after 68 s, when the tests were done | exit 143 after 16 s |
| SIGINT | the launcher alone | not measured | exit 130 after 14 s |
| SIGTERM | the launcher's process group | exit 143 after 14 s | not measured again |
| SIGINT | the launcher's process group | not measured | exit 130 after 14 s |

After each of them no CLI, namespace, forwarding rule, loopback alias or container was
left, `net.ipv4.ip_forward` had its old value and the lock was free. The first attempt at
the SIGINT rows before the change was void: the probe started the launcher as a background
job of a script, where SIGINT is ignored.

### MS-TOOLING-24: tests that outlive an interrupted runner

**Mechanism.** `_run_owned_command` sent SIGTERM to the process group of pytest and waited
five seconds. A longer teardown made the wait raise `TimeoutExpired`. The caller took that
for a failure of the runner and returned 2, and pytest with its CLIs kept running while
the launcher took Compose down.

**Reproduction.** `test_interrupted_runner_leaves_nothing_of_its_command_running` with a
command that ignores SIGTERM got `TimeoutExpired`, and the command was still running.

**Fix.** `157179db`. After the wait, or a second interruption, the group is killed.

This path runs only under `run-in-user-namespace.sh`, which this machine cannot start. The
test uses real processes, without namespaces.

### Does the harness notice a failure?

Three scenarios were broken on purpose and run through `run-privileged.sh`. Each ended
with exit status 1, three `debug.json` files (one per attempt) and no leftover:

| Change to `smoke_session.yaml` | Result |
|---|---|
| The awaited session status can never arrive | failed after 3 attempts, 62 s |
| The expected ack of `start_session` is `ok: false` | failed after 3 attempts, 17 s |
| `expect_absent` for the session status that does arrive | failed after 3 attempts, 24 s |

Three changes to `harness/topology.py` were run the same way:

| Change | Before | After the new tests |
|---|---|---|
| `_apply_profile` applies nothing | 5 passed | 3 failed (`wan`, `bad_mobile`, `satellite`) |
| `teardown` removes nothing | 1 passed, and left 2 namespaces and 4 rules | failed |
| `cut` drops nothing | failed | not run again |

### MS-TOOLING-30 and 31 (suspected, by reading)

**30.** The `topology` and `cli_pair` fixtures set `test_failed` in `except Exception`.
pytest-timeout and `pytest.fail` raise an exception that does not derive from `Exception`,
so a setup that ends by timeout skips `setup-error.txt` and the DNS log. Teardown still
runs. Not reproduced: it needs a setup that hangs for 240 seconds.

**31.** `run-in-user-namespace.sh` redirects the runner's stderr to `runner.log`, and
`namespace_runner.py` later writes the same file with `write_text`. The shell's handle
keeps its offset, so later stderr output lands behind a gap. Not reproduced: the launcher
cannot start here.

## CI scripts

### MS-TOOLING-13: a flake report of another shape

`report_flakes.py` says that a broken report must not turn a green run red, and caught
`ParseError`, `JSONDecodeError`, `OSError` and `KeyError`. A `test-outcomes.json` that is
not UTF-8, is a list, lists a string as a test, or counts attempts with a word raised
`UnicodeDecodeError`, `AttributeError`, `TypeError` or `ValueError` and ended the step
with a traceback. `conftest.py` writes the file itself, so this needs a damaged artifact.
Four cases of `test_unreadable_report_warns_and_does_not_fail_the_step` failed. Fixed in
`b05752ba`.

### MS-TOOLING-15: a file name in the job selection summary

**Mechanism.** The summary names the first changed file of each job and is printed to the
log. A pull request can add a file whose name has a line break, and the rest of the name
then starts a line. The runner reads a printed line that starts with `::` as a workflow
command, such as `::error::` or `::add-mask::`.

**Reproduction.** `test_file_name_cannot_add_lines_to_the_summary` commits a file named
`test/zoë`, a line break and `::error::forged | by a file name.dart`, and found the line
`::error::forged | by a file name.dart |` in the output.

**Fix.** `3c61cb66`. The name is printed on one line, with `|` escaped.

**Severity.** Low. The pull request already controls the workflow file of its own run, and
the job has a read-only token. Whether the runner still acts on each command was not tried.

### Shell scripts under hostile input

`script_probe.py` ran the scripts with stand-in tools on a reduced `PATH`, in folders with
spaces in their names.

| Script | Input | Result |
|---|---|---|
| `package_release.sh` | 20 tags, among them `v$(touch pwned)`, a tag in backticks, `v;touch pwned`, `v*`, `-v1`, `--help`, `v1 2`, a line break, 300 digits | no command ran and no file left `dist/`. `v1/2`, `v../../x` and the 300 digits failed, the others made 18 packages |
| `package_release.sh` | no `zip` on `PATH` | exit 127 |
| `package_release.sh` | tag `v` | 18 packages named `telepathy--…`. `release.yml` only asks for a leading `v` |
| `package_release.sh` | an older `dist/…-web.zip` | `zip -r` adds to it, and the old entries stay. A fresh checkout has no `dist/` |
| `install_rust_deps.sh` | tools present, tools missing, an empty argument | installs what is missing, with `ninja-build` for `ninja` |
| `scripts/build-linux-installers.sh` | each of seven tools missing, two DEBs, no RPM, an empty DEB, no stable toolchain, a missing target | each ends with status 1 and names the problem |
| `web/fetch_fallback_fonts.sh` | no `flutter`, another font version, fonts up to date, a failed download, a wrong archive | MS-TOOLING-26. The old fonts stay in place when the download or the checksum fails |
| `rust_builder/cargokit/run_build_tool.sh` | no `dart`; started with a relative path | exit 127 without writing the hash. With a relative path it cannot find its package, as upstream. Gradle and CMake pass absolute paths |
| `web/build_web.sh` | a failed toolchain install; started as a program | MS-TOOLING-25 |

The probe's stand-in for `dart` was faulty, so the path of `run_build_tool.sh` that
compiles and runs the tool was not exercised.

## Tests

| Finding | What survived | What was added |
|---|---|---|
| 08 | 154 of 250 mutants of `scenario.py` | 19 tests of the runner's steps with a scripted actor |
| 12 | every mutant of `report_flakes.py` | `test_report_flakes.py`, run by `ci.yml` beside the other script tests |
| 14 | 47 of 196 mutants of `select_jobs.py`, 39 of them names and texts | the job and build names and the summary written out in the test, and the `ios/`, `macos/` and `windows/` paths |
| 16 | 6 of 7 swaps of two builds in `package_release.sh` | the content of each of the 18 packages |
| 17 | a topology without netem, and one without teardown | `test_network_profile_shapes_what_each_client_sends`, `test_topology_teardown_removes_what_setup_created` |
| 20 | 29 mutants of the CLI | tests of the accept prompt's contact, the frontend fault commands, the audio host wrapper, a blocking stall on a one-thread runtime, the sequenced test input, a failing stdin and the echo of a refused line |
| 22 | 35 of 60 mutants of `discovery.py` | the probes against real sockets: status ranges, a silent server, a wrong or echoed DNS reply |
| 23 | 282 of 438 mutants of `namespace_runner.py` | the command runner, the exit status, the mapped-root check and a failing cleanup |
| 27 | 317 of 366 mutants of `conftest.py` | the run summary and the worker count |

## Stress and fuzz runs

| Run | Command | Result |
|---|---|---|
| CLI suite, repeated | `cargo nextest run -p telepathy-cli -j 4 --retries 0 --stress-count 20`, with two mutation runs on the same machine | 20 of 20 iterations passed, 51 tests each, 187 s |
| CLI line fuzz | `cli_fuzz.py`, seeds 1 to 3, 3,000 lines each: commands with random arguments, cut-off JSON, random bytes, 3,000 nested brackets, bad numbers, lone surrogates | every run printed 3,002 lines of valid JSON, one per input line beside `ready` and the `shutdown` ack, and exited with 0 |
| CLI input probes | `cli_probe1.py`, `cli_probe2.py` | the measurements under MS-TOOLING-01 to 07 and 28 |
| System tests | `run-privileged.sh`, 4 workers, 1 iteration | 124 passed and 3 skipped at the start, 169 passed and 5 skipped at `c8f72847`, 225 passed and 8 skipped in 158 s at `fe6334aa`. No test was rerun in any of them |
| Interruptions | 6 runs of `run-privileged.sh` with a signal during six room tests | the table under MS-TOOLING-19 |

The probes and logs are in `~/.quarantine/telepathy-campaign/tooling/`.

## Kimi's candidates

| Candidate | Verdict |
|---|---|
| BC1, non-chat events grow two unbounded queues behind a stalled stdout | Confirmed by a run. Fixed for statistics and video events (MS-TOOLING-07). Left for session statuses, call states, prompts and replies, with the reason given there |
| BC2, stdout write failures are discarded | Confirmed by a run and fixed (MS-TOOLING-06) |
| Weak assertion: CLI output failure policies | The tests of 06 and 07 cover a closed pipe with stdin open, and statistics and video events with nobody reading |

## Read and not run

**Workflows.** All ten were read for token scope, script injection and what a pull request
from a fork can reach. Nothing new was found beyond the security audit of 2026-12-19, whose
fixes hold: third-party actions are pinned to commits and `test_action_pins.py` checks it,
the tag reaches `package_release.sh` through the environment, Python packages install with
`--require-hashes`, and the Compose images are pinned by digest. Observations:

- Every job's condition is `!cancelled() && !failure() && contains(…)`. When `Select Jobs`
  fails, the others are skipped. A branch rule that only requires those jobs treats a
  skipped job as passed. Whether such a rule exists is a repository setting.
- `Release` runs for every completed `CI` run and filters on a successful tag push, then
  checks that the tag still points at the commit CI built. A pull request from a fork
  cannot pass that filter.
- `deploy_web` and `update_website` hold their secrets in jobs that run no code from a
  pull request. `update_website` runs `npm run update-release` from the website's
  repository with the deploy key in place, so it trusts that repository.
- `star-history.yml` has `contents: write` for the whole workflow. Its one job needs it.
- `build-linux-arm64.yml` pipes `sh.rustup.rs` into `sh` and pulls `ubuntu:<version>` by
  tag. Both are in the audit's hardening list.

**Platform code.** The manifests, entitlements, plists, Gradle files, Podfiles, the runners
in C++ and Swift, the Inno Setup script and the package configurations were read. Each
point found is already in `docs/findings/2026-12-19-security-audit/HARDENING.md`: the
Android release build signs with the debug key, `allowBackup` keeps its default, four
prebuilt `libc++_shared.so` files are committed without a recorded origin, and the macOS
sandbox entitlements are never applied because the builds are unsigned.

The runners were compared with the templates of Flutter 3.50.1. Eleven files are the template
unchanged: the Windows `flutter_window` and `win32_window` sources and headers, `utils.h`, `resource.h` and the
`CMakeLists.txt` of `windows/runner` and `windows/flutter`, `linux/flutter/CMakeLists.txt`, and the macOS
`AppDelegate.swift` and `MainFlutterWindow.swift`. The others differ by the project name,
the window title and size, three older Windows versions in the manifest, and by being an
older template: `linux/my_application.cc`, `linux/CMakeLists.txt`, `ios/Runner/AppDelegate.swift`
and `windows/runner/utils.cpp`. The current template of `utils.cpp` bounds the length of a
command-line argument with `wcsnlen` before converting it, and the repository's copy still
uses `wcslen`. The Xcode projects and storyboards were not read line by line.

**Cargokit.** `rust_builder/cargokit` was compared with the copy in
`flutter_rust_bridge_codegen` 2.13.0. Every file differs, by 582 lines in all, because the
repository's copy is an older import with its own changes. It could not be compared with
the version it was imported from, which is not on this machine. The nine files changed
since the import (`e791e9f2`) were read: the toolchain follows `RUSTUP_TOOLCHAIN`, the tool
resolves with the committed `pubspec.lock`, Gradle 9 gets `ExecOperations`, and RISC-V
Linux is a target. The other files were not read line by line.

**Generated files.** `linux/flutter/generated_plugin*`, `windows/flutter/generated_plugin*`
and `macos/Flutter/GeneratedPluginRegistrant.swift` were skipped.

## Not covered

- `run-in-user-namespace.sh` and the namespace runner's `main`: user namespaces are
  blocked here. Their tests use stand-in commands.
- `system-tests/browser`: `run.sh` was tested with stand-in commands and `peers.py` was
  read. `conftest.py` and `web_app.py` were skimmed, and `test_browser_calls.py` was not
  read. They need a web build, which was not made, so none of them was run or mutated.
- `system-tests/tests/test_scenarios.py`: its fixtures and helpers were read, its 3,100
  lines of tests were not all read. It ran in every system-test run. `test_topology.py`
  was read by its test names only.
- `smoke_web.py` and `star_history.py` have no tests and got none. The first needs Chrome
  and a web build. The second raises `IndexError` for a repository without stars, which was
  read and not run.
- `harness/process.py`: mutated, and its 187 survivors got no new tests.
- `harness/topology.py`: mutated only against its unit tests, which replace the commands.
  Three hand-made mutants ran against the privileged suite. A full mutation run there would
  take about a minute per mutant.
- The PowerShell and macOS installer scripts, the Inno Setup script and every platform build.

