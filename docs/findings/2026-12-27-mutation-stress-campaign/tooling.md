---
title: Mutation and stress campaign, tooling
date: 2026-12-27
module: telepathy-cli, system-tests, CI scripts
tags: [mutation-testing, fuzzing, cli, ndjson, system-tests, harness, ci, launchers, user-namespaces]
problem_type: runtime-error
---

# Mutation and stress campaign: tooling

Scope: `rust/telepathy-cli`, `system-tests/`, `.github/scripts/`, `.github/workflows/`,
`scripts/`, `web/`, `rust_builder/` and the hand-written code under `android/`, `ios/`,
`linux/`, `macos/` and `windows/`, at `a485f97b`.

The machine is Linux. In the first pass it blocked user namespaces for its users, so the
system tests ran through `system-tests/run-privileged.sh` and `run-in-user-namespace.sh`
was only read. Since the restart of 2026-12-28 its users can make namespaces. The second
pass ran that launcher, its tests and the mutants of the harness as the normal user.
Nothing for Windows was built or run, and iOS and macOS only for the last part. Android was
built and run on 2026-12-29 and 2026-12-30 in an emulator, and no phone was used.

The record has seven parts. The sections up to [Second pass](#second-pass) describe the
first pass at `f5002e63`. They are kept as written, apart from the status of a finding
that a later part closed. [After the merge](#after-the-merge) answers two reviews of the
merged campaign code, and [After the coverage run](#after-the-coverage-run) tests the
commands of the CLI that no test sent. [On an Android emulator](#on-an-android-emulator)
runs the app there, [Android after #220](#android-after-220) runs it again with #220 merged,
and [After encrypted contact lookups](#after-encrypted-contact-lookups) covers the rest of #220
with a run on macOS and iOS. The table of findings covers all seven.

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
| MS-TOOLING-25 | Bug | Low | `web/build_web.sh` | No interpreter line and no errexit | Fixed, `a2a52534` |
| MS-TOOLING-26 | Bug | Low | `web/fetch_fallback_fonts.sh` | A missing `flutter` is reported as a changed font version | Fixed, `69890c55` |
| MS-TOOLING-27 | Missing test | - | `system-tests/conftest.py` | The run summary that the flake report reads has no test | Added |
| MS-TOOLING-28 | Bug | Low | `telepathy-cli` `runner.rs` | SIGINT does not end a CLI that waits to write to a stdout nobody reads | Fixed in the second pass |
| MS-TOOLING-29 | Bug | Low | core `media/controls.rs` | The core takes a level that is not finite | Fixed as [MS-AUDIO-16](audio.md#ms-audio-16-levels-that-are-not-finite) |
| MS-TOOLING-30 | Bug | Low | fixtures in `test_scenarios.py` | A setup that ends by timeout writes no setup artifacts | Reproduced and fixed in the second pass |
| MS-TOOLING-31 | Bug | Low | `run-in-user-namespace.sh` | `runner.log` is written through two handles | Reproduced and fixed in the second pass |
| MS-TOOLING-32 | Bug | Low | `telepathy-cli` `input.rs` | A line of exactly the limit that ends in CRLF is refused | Fixed |
| MS-TOOLING-33 | Bug | Medium | `harness/namespace_runner.py` | A second signal, or one while the tests start, leaves pytest running | Fixed |
| MS-TOOLING-34 | Bug | Medium | the three launchers | A launcher waits for good for tests that ignore SIGTERM | Fixed |
| MS-TOOLING-35 | Bug | Medium | the three launchers | A second signal ends the cleanup half way | Fixed |
| MS-TOOLING-36 | Bug | High | `run-in-user-namespace.sh` | Started as root, the launcher unmounts `/dev` and `/sys` of the host | Fixed |
| MS-TOOLING-37 | Bug | Low | `harness/topology.py` | `reset_tcp` stalls the connections it should reset | Fixed |
| MS-TOOLING-38 | Bug | Low | `star_history.py` | A repository without stars ends the script with `IndexError` | Fixed |
| MS-TOOLING-39 | Bug | Low | `system-tests/conftest.py` | A test that fails only in its teardown keeps no `debug.json` | Fixed |
| MS-TOOLING-40 | Missing test | - | `harness/process.py` | Starting, stopping and reading a CLI has no test | Added |
| MS-TOOLING-41 | Missing test | - | `system-tests/conftest.py` | The hooks and fixtures run only inside the system tests | Added |
| MS-TOOLING-42 | Missing test | - | `harness/topology.py` | No test compares the topology with the kernel | Added |
| MS-TOOLING-43 | Missing test | - | `web/startup.js`, `smoke_web.py` | The startup page and the smoke check have no test | Added |
| MS-TOOLING-44 | Missing test | - | `system-tests/browser` | The helpers of the browser tests have no test | Added |
| MS-TOOLING-45 | Weak test | - | `run-in-user-namespace.sh` and its runner | The launcher had never run the suite, and two tests fail under it | Improved |
| MS-TOOLING-46 | Bug | Low | `system-tests/conftest.py` | A test whose worker died has the worker's platform as its reason | Fixed |
| MS-TOOLING-47 | Missing test | - | the three launchers | No test makes a step before or after the tests fail | Added |
| MS-TOOLING-48 | Bug | Low | `stop-command.sh` | After Ctrl-C a launcher waits 30 seconds for tests that have stopped | Fixed |
| MS-TOOLING-49 | Weak test | - | `harness/scenario.py` | An `expect_absent` that stops at the first other line passes | Improved |
| MS-TOOLING-50 | Weak test | - | `tests/test_namespace_runner.py` | The SIGINT cases of the launcher test fail under a pytest that ignores SIGINT | Improved |
| MS-TOOLING-51 | Bug | Medium | `telepathy-cli` `callbacks.rs` | Session statuses, call states and accept prompts queue without a bound behind a stalled stdout | Fixed |
| MS-TOOLING-52 | Bug | Low | `stop-command.sh` | A process that the tests of an interrupted launcher leave running outlives it | Fixed |
| MS-TOOLING-53 | Bug | Low | `run-in-user-namespace.sh` | A `slirp4netns` that ignores SIGTERM holds the launcher for good | Fixed |
| MS-TOOLING-54 | Missing test | - | `telepathy-cli` `runner.rs` | Nine audio commands are sent by no test, and `set_muted` and `stop_session` by none that checks what they do | Added |
| MS-TOOLING-55 | Bug | High | `android/app/src/main`, `lib/core/calls/mobile_call.dart` | On Android 16 a call or room ended about 40 seconds after the app left the front | Fixed |
| MS-TOOLING-56 | Bug | Medium | `android/app/src/main/AndroidManifest.xml` | A change of the system's font weight recreates the activity and ends a call | Fixed |
| MS-TOOLING-70 | Bug | Low | `telepathy-cli` `runner.rs` | A server URL that is refused at the start is not named | Fixed |
| MS-TOOLING-80 | Missing test | - | `system-tests/tests` | No system test shows that a contact is looked up on the PKARR server alone | Added |
| MS-TOOLING-81 | Cleanup | - | `system-tests/`, skill, `CONTRIBUTING.md` | An attribute and the wording of the DNS path were left | Removed |
| MS-TOOLING-82 | Docs | Low | `docs/CLI.md`, `PRIVACY.md` | Neither says what the end of DNS lookups does to removed options, to older versions and to servers of one's own | Fixed. The effective date is open |
| MS-TOOLING-83 | Flaky test | Low | `tests/pytest_hooks/test_session.py` | The stand-in CLI wrote its error output after it reported ready, and the test could stop it in between | Fixed, `56945b81` |

Solution notes:
[command lines](../../solutions/runtime-errors/cli-command-lines-read-the-wrong-way-2026-12-27.md) (01, 02, 03, 05, 21, 32),
[output nobody reads](../../solutions/runtime-errors/cli-output-nobody-reads-2026-12-27.md) (04, 06, 07, 28, 51),
[scenarios](../../solutions/conventions/system-test-scenarios-that-cannot-pass-by-accident-2026-12-27.md) (08 to 11, 17, 37, 42, 49) and
[launchers and reports](../../solutions/workflow-issues/test-launchers-and-reports-under-interruption-2026-12-27.md) (13, 15, 18, 19, 24, 30, 31, 33 to 36, 38, 39, 46, 48, 52, 53).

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

Session statuses, call states and prompts were changed after the merge, see
[MS-TOOLING-51](#ms-tooling-51-statuses-call-states-and-prompts-behind-a-stalled-stdout).

### MS-TOOLING-21: `--bind-address` and `TELEPATHY_BIND_ADDRESSES`

**Mechanism.** `docs/CLI.md` says that a flag wins over its environment variable. The flag
added its address to the list from the environment.

**Reproduction.** `bind_address_flags_replace_the_addresses_of_the_environment` got
`["127.0.0.1", "10.0.0.7", "::1", "192.0.2.7"]` instead of the two addresses of the flags.

**Fix.** `cb4f7a29`.

### MS-TOOLING-28: SIGINT while the output is not read (open after the first pass)

Fixed in the second pass, see [below](#ms-tooling-28-sigint-while-the-output-is-not-read-fixed).

With stdout open and unread, a `shutdown` is acknowledged into the queue and the process
then waits for the writer. The run loop has ended by then, so nothing polls SIGINT, and
tokio's handler has replaced the default action. The process ends only when its output is
read, or on SIGTERM. Measured with the probe `cli_probe2.py` at `a485f97b`: still running
after `shutdown`, two SIGINTs and a closed stdin, and exit status 0 once the 60 MB were
read.

It is open because the fix reaches into how the runtime is shut down: a write to stdout runs
on tokio's blocking pool, and dropping the runtime waits for it. The system-test harness
reads stdout until the end and stops a CLI with SIGTERM, so it does not depend on this.

### MS-TOOLING-29: the core takes a level that is not finite

`TelepathyHandle::set_input_volume`, `set_rms_threshold` and `set_output_volume` take any
`f32`. The CLI no longer passes one on, and the app's sliders cannot produce one. The check
belongs in the core, and [MS-AUDIO-16](audio.md#ms-audio-16-levels-that-are-not-finite) added it.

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

### MS-TOOLING-30 and 31 (suspected after the first pass)

Both were reproduced and fixed in the second pass, see [below](#ms-tooling-30-and-31-fixed).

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

The probes and logs are not in the repository.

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

## Not covered in the first pass

The second pass covered some of these. Its own list is at the end.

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

## Second pass

The commits after `f5002e63`. The pass answers the two reviews, repeats the mutation runs of
the harness without root, runs the user-namespace launcher for the first time, and adds
MS-TOOLING-32 to 50. A workspace restart ended the engineer of the first pass on
2026-12-28, and another one finished it from `da4852ce` on.

### How it ran

- Nothing ran as root except the unmodified `system-tests/run-privileged.sh`, started as
  the normal user. Every result between 03:55 and 08:04 UTC on 2026-12-28 is void and none
  is used here.
- Python mutants ran in copies of the tree made with `git archive` from a commit, four at
  a time (`par.py`), as the normal user, with pytest's reruns off and `-x`. A mutant that
  ran into the time limit counts as caught.
- A file was mutated in stages. The first stage ran every mutant against the fast tests.
  The later stages ran only the survivors, against slower tests, and at the end against
  the tests of the final tree.
- Mutants that only the kernel can notice ran in a user, network and mount namespace of
  the normal user (`rootless-lane.sh`, `unshare --user --map-root-user`). The root of such
  a namespace has no rights over the host, and its mounts do not propagate to the host's.
  This is another thing than the root run that the campaign forbids since MS-TOOLING-36.
  It is named here so that the stages can be discarded if the rule is read more strictly:
  the second and third stage of `topology.py` and of `namespace_runner.py`, and the
  user-namespace tests in the shell mutation of the launchers.
- The baseline of the fast tests ran ten times in a row under the load of the mutation
  runs, without a failure. The tests that killed the mutants of a stage are listed per
  stage in `kills.py`'s output. No test that fails on the unmodified tree is among them.

### Baseline of the second pass

| Suite | Command | Result |
|---|---|---|
| Harness without root, at `dc878b4a` | `pytest tests/test_<name>.py --test-iterations 1 -p no:rerunfailures` with `SYSTEM_TEST_WORKERS=0`, one file at a time | `test_cli_process` 11, `test_process` 12, `test_normalization` 4, `test_session` 7, `test_ordering` 23, `test_topology` 21 and 2 skipped, `test_namespace_runner` 61 and 2 skipped, `test_discovery` 18, `test_scenario` 51 passed. `test_network` 6 and `test_user_namespace` 4 skipped |
| Browser harness, at `381bed20` | `pytest test_harness.py test_startup.py` in `system-tests/browser` | 38 passed in 167 s |
| User-namespace launcher, at `da4852ce` | `system-tests/run-in-user-namespace.sh` without a command, as the normal user | "namespace preflight passed (native Linux)" |
| System tests under the user-namespace launcher, at `3018d0b5` | `SYSTEM_TEST_WORKERS=4 system-tests/run-in-user-namespace.sh … pytest system-tests/tests --test-iterations 1` | 2 failed, 281 passed, 27 skipped, 4 rerun in 165 s. See MS-TOOLING-45 |

### The reviews

| Review | Point | Answer |
|---|---|---|
| Kimi 1 | KIMI-TOOLING-01, an exact-limit line with CRLF is refused | MS-TOOLING-32, `9edda0b4` |
| Kimi 1 | KIMI-TOOLING-02, SIGINT while a stalled stdout is written | MS-TOOLING-28, `7d6a0ae3` |
| Kimi 1 | KIMI-TOOLING-03, a second interrupt leaves pytest running | MS-TOOLING-33, `6c2e17b5` |
| Kimi 1 | KIMI-TOOLING-04, the launchers wait for good after SIGTERM | MS-TOOLING-34, `fe79b83e` and `da4852ce` |
| GLM 2 | Medium, `run-in-user-namespace.sh` has no bounded stop | MS-TOOLING-34, `da4852ce`. The launcher uses `stop_command`, and the test of the other two launchers covers it |
| GLM 2 | Low, `stop_command` waits for every background job | `da4852ce`. It waits for the job it was given. `eed8d496` later added a second check, see MS-TOOLING-48 |
| GLM 2 | Low, the solution note claims the bounded stop for all launchers | True since `da4852ce`. The note also says how to tell whether a job still runs |

### Findings of the second pass

The table of findings at the top of this record lists MS-TOOLING-32 to 50. The sections
below describe them, and what became of 28, 30 and 31.

### MS-TOOLING-28: SIGINT while the output is not read (fixed)

Kimi's KIMI-TOOLING-02. The first pass left this open. `7d6a0ae3` races the last wait for
the writer against SIGINT, and `main` shuts the runtime down in the background, because a
plain drop waits for the blocking write to stdout. A second SIGINT gives the remaining
output one second and exits with status 1. `docs/CLI.md` says so.

**Reproduction.** `sigint_ends_a_shutdown_that_waits_for_a_reader` and
`a_second_sigint_ends_a_running_cli_whose_output_nobody_reads` got no exit status within
11 seconds. GLM removed each half of the fix in turn, and both tests failed each time.
`a_slow_reader_gets_every_reply_after_shutdown` checks that a reader that keeps reading
still gets every reply and status 0.

### MS-TOOLING-30 and 31 (fixed)

**30.** Reproduced with a session of its own: a `topology` fixture whose setup sleeps, under
a timeout of one second, wrote no `setup-error.txt`. `0389e438` catches `BaseException` in
the fixture, passes a skip on, and writes `cleanup.json` on every path, with the error of a
teardown that fails. `test_setup_that_times_out_keeps_its_evidence` covers both.

**31.** Reproduced in a real user namespace: `runner.log` held the exit status and not what
the tests wrote to stderr. `7bb81540` makes both writers append.
`test_launcher_runs_the_tests_in_a_network_of_their_own` reads the log.

### MS-TOOLING-32: a line of exactly the limit with a CRLF ending

Kimi's KIMI-TOOLING-01. The reader counted the carriage return of a CRLF ending towards
the limit, so a line of exactly 16 MiB that ended in CRLF was refused, and the same line
with a bare line feed was read.

**Reproduction.** `the_line_ending_does_not_count_towards_the_limit` got `TooLong` for
`12345678\r\n` under a limit of eight bytes.

**Fix.** `9edda0b4`. The reader takes one byte more before the line feed and refuses a line
that is still over the limit without its carriage return. A last line without a line feed
keeps its carriage return as content.

### MS-TOOLING-33: an interrupted runner that is interrupted again

Kimi's KIMI-TOOLING-03. The signal handler of `_run_owned_command` raised an exception. A
second SIGTERM or SIGINT raised it inside the cleanup, between the SIGTERM for the process
group and its SIGKILL, and a signal that arrived while `Popen` started the command raised
it before the runner knew the process. In both cases pytest and its CLIs kept running
while the launcher took the services down.

**Reproduction.** `test_interrupted_runner_leaves_nothing_of_its_command_running` with
signals for 0.4 seconds, and `test_signal_while_the_command_starts_stops_the_command`.

**Fix.** `6c2e17b5`. The handler sets a flag. The runner waits for the command in steps of
0.2 seconds and reads the flag between them. The group is killed even when its leader has
stopped.

### MS-TOOLING-34: a launcher waits for good for tests that ignore SIGTERM

Kimi's KIMI-TOOLING-04, and GLM's medium point for the third launcher.

**Mechanism.** The cleanup sent SIGTERM to the test command and then waited for it without
a bound. Since MS-TOOLING-35 the cleanup also ignores further signals, so only SIGKILL
ended such a launcher. That leaves `slirp4netns`, the Compose services and the state folder
behind.

**Reproduction.** `test_terminated_launcher_stops_its_tests_and_cleans_up` with a test
command that ignores SIGTERM. For `run-in-user-namespace.sh` the two cases ran into the 30
seconds of the test: "2 failed, 2 passed in 31.76s".

**Fix.** `fe79b83e` for `run-privileged.sh` and `browser/run.sh`, `da4852ce` for
`run-in-user-namespace.sh`. `stop_command` in `stop-command.sh` sends SIGTERM, waits 30
seconds and then kills the command with every process below it. It waited until the
launcher had no background job at all (GLM's low point). The third launcher has a second
job, `slirp4netns`, so the function now waits for the job it was given. `kill -0` does not
serve for that, because a job that has ended is a zombie until the launcher waits for it.

**Checked with mutants.** Ten changes to `stop-command.sh` and the launcher were applied by
hand, as the normal user with stand-in commands. All ten fail the test. One of them, a
wait for every job, survived the first version of the test, which did not look at how long
the launcher waited. The test now counts the seconds of the grace period.

**Measured.** See [Interrupting the user-namespace launcher](#interrupting-the-user-namespace-launcher).

### MS-TOOLING-35: a second signal ends the cleanup half way

The cleanup of each launcher began with `trap - EXIT INT TERM`. That restores the default
action, so a second Ctrl-C during `docker compose down` ended the script between two steps
and left the services, the forwarding setting or the state folder.

**Reproduction.** `test_second_signal_does_not_cut_the_cleanup_short`, 24 of 24 cases
without the fix in GLM's run.

**Fix.** `95cf6c2e`. The cleanup ignores SIGINT and SIGTERM until it exits.

### MS-TOOLING-36: the user-namespace launcher, started as root, unmounts `/dev` and `/sys` of the host

This is the fault of 2026-12-28, about 04:00 UTC. The campaign caused it.

**Mechanism.** `run-in-user-namespace.sh` took no notice of being root. It starts
`slirp4netns --enable-sandbox`. The sandbox of slirp4netns 1.2.1 makes only `/` private,
without its submounts, then pivots into an empty root and detaches the old one. For a user
that happens in a mount namespace owned by the user namespace, where the mounts of the host
are slaves, and nothing leaves it. For real root there is no user namespace. The submounts
of a shared `/dev` and `/sys` keep their shared propagation, and detaching them unmounts
them on the host too.

**Trigger.** The launcher started as root on a host whose `/dev` or `/sys` is mounted
shared. The first pass could not start the launcher as a user, because this machine blocked
user namespaces then, and a run of it as root with a stand-in for `unshare` and the real
`slirp4netns` took away the device files, `/dev/pts` and the cgroup files of the whole
workspace. No process could start until the owner restarted it. `slirp.log` of that run
ends with "cannot remount / as read-only", which the sandbox prints after it has detached
the old root.

**Reproduction.** `test_launcher_refuses_root_before_it_runs_anything` runs each launcher
as root with a stand-in for every command it could start. Without the fix:
"1 failed, 1 passed, 2 rerun", the stand-ins were called. The test runs under
`run-privileged.sh`. It is not reproduced with the real `slirp4netns`, for the obvious
reason.

**Fix.** `dc878b4a`, by the lead. The launcher exits with status 2 before it looks for a
command when `EUID` is 0, as `run-privileged.sh` already did. The tests that need root for
their namespaces start the launcher with `setpriv` as the user, with the three capabilities
its `unshare` needs. With the fix: "6 passed in 4.70s".

**Severity.** High for a shared machine. The launcher is documented as the path without
root, and `SYSTEM-TESTS.md` and the system-tests skill now say never to start it as root.

**Rule for the rest of the campaign.** Nothing ran as root except the unmodified
`run-privileged.sh`, started as the normal user. The second pass ran the launcher and every
mutant as the normal user.

### MS-TOOLING-37: `reset_tcp` stalls the connections it should reset

**Mechanism.** `reset_tcp` added `iptables -I OUTPUT -p tcp -j REJECT --reject-with
tcp-reset` in the namespace of a client. The resets that this rule makes the kernel send
pass the same chain and were rejected too. The client saw its own connections fail, and
the peer and the relay saw nothing, so their side of each connection stalled until a
timeout.

**Found by** `test_network.py`, which runs the topology against the kernel. A probe with
two namespaces (`reset_probe.sh`) gave, for the old rule, a timeout after three seconds on
an open connection and on a new one. With the new rule the open connection is reset and a
new one is refused at once.

**Reproduction.** `test_reset_tcp_refuses_connections_and_nothing_else`: a new connection
must be refused at once, a ping must still pass, and a connection after `allow_tcp` must
work.

**Fix.** `6f438ad7`. The rule leaves packets with the RST flag alone. One scenario uses
`reset_tcp` (`test_scenarios.py`, the relay reconnect of a caller). The second pass ran it
in both launchers.

### MS-TOOLING-38: the star history of a repository with no stars, or with one

`star_history.py` raised `IndexError` for an empty list of stars and failed its scheduled
job. With one star, or with every star on one day, the filled area ended at the left edge
and covered nothing.

**Reproduction.** `test_star_history.py`, seven tests against a stand-in for GitHub's API.
Without the guard for an empty list one of them ends with the `IndexError`.

**Fix.** `da5f3e0c`. An empty history draws the frame and "0 stars". The area closes at the
last point that was drawn. `ci.yml` runs the test beside the other script tests.

### MS-TOOLING-39: a test that fails only in its teardown keeps no `debug.json`

**Mechanism.** `conftest.py` wrote `debug.json` from an autouse fixture,
`record_test_artifacts`. A fixture is torn down before the fixtures that were set up before
it, and pytest makes the teardown report only after all of them. The fixture read
`rep_teardown`, which did not exist yet. A test that failed in the teardown of another
fixture, for example by a CLI that outlived it or by a topology that could not be removed,
was reported as failed and kept no `debug.json` under `--save-artifacts failures`, and
`reports.teardown`, which the artifact-analysis skill lists, was empty in every file.

**Trigger.** Any failure after the call of a test: `CLI processes outlived their test`, an
error in `terminate_all`, a failing `TopologyManager.teardown` in a room fixture.

**Reproduction.** `test_failure_in_teardown_keeps_its_evidence` runs a session of its own
with a room fixture whose teardown raises and a test that leaves a CLI running. Both were
reported and neither had a `debug.json`. The older
`test_session_reports_every_failure_and_keeps_its_evidence` had the gap written into its
expected set.

**Fix.** `381bed20`. A hook wrapper around `pytest_runtest_teardown` writes the file. It
sees the error of the whole teardown, and the CLIs have stopped by then, so their output is
complete. An error while writing still fails the test, as it did from the fixture.

### MS-TOOLING-40 to 44: files that no test ran

| Finding | File | What was missing | Added |
|---|---|---|---|
| 40 | `harness/process.py` | The first pass left 187 of 368 mutants alive and wrote no test | `test_process.py`: start, stop, kill, crash, restart, the readers, a failed start, groups (`6b3c7221`, `5b5fdb53`), and in this pass a cancelled stop, a reply with an id that cannot be hashed, a CLI that closes its output and runs on, and commands the harness must pass on unchanged (`3018d0b5`) |
| 41 | `system-tests/conftest.py` | The hooks and fixtures ran only inside real system tests, where nothing looks at them | `test_session.py` runs a pytest session of its own with the real `conftest.py`: outcomes, reruns, leaked CLIs, seeds, artifacts (`69d6e454`, `95880a8b`), and in this pass an empty seed and the rooms a failed test keeps in `debug.json` (`1a3d8c6c`) |
| 42 | `harness/topology.py` | The unit tests replace every command, and the scenarios pass on any network that works | `test_network.py` sets the topology up in a namespace of its own and reads the kernel's state (`6c571d2b`, `11b0e513`). It found MS-TOOLING-37 |
| 43 | `web/startup.js`, `web/index.html`, `smoke_web.py` | No test | `test_startup.py` with a real browser (`70d61cda`), and in this pass a console error that breaks no policy and a `_headers` file with a second rule (`71ce2a9c`) |
| 44 | `browser/conftest.py`, `web_app.py`, `peers.py` | The helpers of the browser tests were only read | `test_harness.py` against a small page in place of the app (`f80f6738`) |

### MS-TOOLING-45: the user-namespace launcher had never run its tests

**Mechanism.** CI uses `run-privileged.sh`, and the first pass could not start the other
launcher. Since the restart of 2026-12-28 this machine lets its users make namespaces, and
the second pass ran the whole suite through `run-in-user-namespace.sh` as the normal user.
Two tests that the campaign had added failed there: "2 failed, 281 passed, 27 skipped, 4
rerun in 164.72s". Both compared addresses with those of the privileged run. Under this
launcher `TELEPATHY_DISCOVERY_HOST` is set, and the topology then gives every client that
host. The four reruns are the two reruns of each of them.

**Fix.** `5f3f0bed` takes the variable out of both tests. `c1eba44a` lets
`test_user_namespace.py` run as the user, with the real `unshare`, where the host allows
it. Until then its tests ran only as root under `run-privileged.sh`. It has five now.

### MS-TOOLING-46: a test whose worker died has the worker's platform as its reason

**Mechanism.** xdist reports a worker that died as plain text: the platform line of the
worker, then "worker 'gw0' crashed while running" and the test. `_failure_headline` in
`conftest.py` takes the message of the crash entry, and for a report without one the first
line of the text. `test-outcomes.json` and the flake report in CI then gave
"[gw0] linux -- Python 3.12.3 /…/python" as the reason of the failure.

**Trigger.** A pytest worker that the kernel kills, for example when the workspace has no
task or no memory left, which the system-tests skill names as the usual environment
failure.

**Reproduction.** `test_worker_that_dies_is_a_failure_and_leaves_no_cli` runs a session of
its own in which a test starts a CLI and kills its worker. All three reasons were the
platform line.

**Fix.** `e3018464`. For a report without a crash entry the reason is the last line of its
text.

**Also seen in that session.** The test is run three times, each on a new worker, and
counts as failed. The CLI of each worker dies with it, through `setpriv --pdeathsig KILL`.
With `-p no:rerunfailures` xdist's `loadgroup` scheduling gives the test to every new
worker until it has replaced four workers per configured worker, and then ends the session.
Nothing in the repository runs the suite that way.

### MS-TOOLING-47: the launchers when a step before or after the tests fails

**What survived.** Deleting single lines of the three launchers (`shmut.py`) left these
alive after the tests of MS-TOOLING-19, 34 and 35:

- `set -euo pipefail` in all three, and the line that starts the services in
  `browser/run.sh`. No test made a step before the tests fail.
- `wait-for-discovery.py` in two launchers. Tests would start against services that are
  not ready.
- `set +e` at the start of the cleanup. With errexit on, the first failing step of a
  cleanup ends it, and the forwarding setting, the loopback alias and the state folder
  stay.
- The checks for Compose and for sudo, and the usage message of `browser/run.sh`.
- The handling of a `slirp4netns` that fails or never gets ready, and of a namespace that
  ends or never starts.
- The explicit variables on the `sudo` command line of `run-privileged.sh`, because the
  stand-in for `sudo` kept the whole environment, and the `unset` of the variables of the
  other launcher.
- The exit status in `runner.log`, the captured service logs and the mode of the folders
  in `run-privileged.sh`.

**Added.** `173ddd1b`, `3c329c39`, `3027a146` and `732a220e`: 18 cases in
`test_namespace_runner.py`, beside the three of MS-TOOLING-48.
Each runs the real launcher as the normal user with stand-in commands and checks the exit
status, that no test started, that Compose was taken down, and that no state folder,
namespace process or `slirp4netns` is left.

**No bug found.** Every launcher already behaved as the new tests ask.

### MS-TOOLING-48: after Ctrl-C a launcher waits 30 seconds for tests that have stopped

**Mechanism.** A launcher waits for its tests with `wait`, and its SIGINT trap leaves that
wait. When the tests end at the same moment, bash can leave the wait after it has reaped
them and before it has recorded their end. The job table then lists the job as running for
as long as the script lives. `stop_command` asked only `jobs -rp`, so it waited out its 30
seconds, printed "the tests did not stop within 30 seconds and were killed", and sent
SIGKILL to the process tree of a pid that was no longer its own, with `sudo` in
`run-privileged.sh`.

**Trigger.** SIGINT for the launcher and the tests at once, which is what Ctrl-C in a
terminal sends, with tests that stop quickly.

**Found by** a test for a surviving line of the launchers that sent SIGINT to the process
group. It failed once in five runs on the unmodified launcher.

**Reproduction.** By the race itself (`probe_ctrl_c.py`): 2 of 105 runs of
`run-privileged.sh` and 2 of 40 of `browser/run.sh` took 30.2 seconds and printed the
message, and the process list showed the launcher alone with its `sleep 1`. The race cannot
be forced, so `test_launcher_does_not_wait_for_tests_that_bash_lost_track_of` gives the
launcher a `jobs` that never forgets a job, through `BASH_ENV`. It failed for all three
launchers with 30 seconds counted.

**Fix.** `eed8d496`. A job counts as running only while `jobs -rp` lists it and `kill -0`
finds its process. `kill -0` alone does not serve, because a job that has ended is a zombie
until bash notices it. After the fix: none of 160 runs of `run-privileged.sh` and none of
100 of `browser/run.sh`.

**Not tested.** Whether the tests get the SIGINT of the terminal themselves (the
`trap - INT QUIT` in the subshell of two launchers). The test that found this bug checked
it, and it raced the SIGINT against the SIGTERM that the launcher's cleanup sends a moment
later: it failed on the unmodified launcher in 3 of 5 runs, so it was not kept.

### MS-TOOLING-49: an `expect_absent` that does not read its whole window

**What survived.** Four mutants of the loop that looks for a forbidden event, and one of
the restart step:

- `continue` replaced by `break` at a line that is no event, and at an event of another
  type. The scan then ends at the reply to the step's own command, or at the first
  statistics sample, and a forbidden event behind it is missed. A scenario passes that
  should fail.
- The comparison with the expected fields forced to true, so that any event of the
  forbidden type counts, and the awaited event itself placed inside the window. Both make
  a correct scenario fail.
- The line that forgets how much of an actor's output was read when the actor restarts.
  The restarted CLI has a new and shorter record, the old count points behind its end,
  and the window stays empty.

**Added.** `f945616a` and `eae6ceeb`: three tests with a scripted actor. Each of the five
mutants was applied by hand and failed one of them. No scenario in the repository met any
of them, and the runner was right in each case.

**Also added.** `c036c59c`: one expected string, or a list of one, must equal the actual
string. Three mutants compared it as a part of the actual one, so that `Ended` matched
`CallEnded`, and passed the tests. Each was applied by hand and fails now.
### MS-TOOLING-50: the SIGINT cases of the launcher test under a pytest that ignores SIGINT

**Mechanism.** A shell without job control makes a background job ignore SIGINT. Python
keeps that when it starts, every process it starts inherits it, and bash cannot trap a
signal that was ignored when it started. `test_terminated_launcher_stops_its_tests_and_cleans_up`
sends SIGINT to a launcher that it started itself. Under a pytest that ignores SIGINT the
launcher ignored it too, and the test waited out its 30 seconds.

**Trigger.** pytest, or `run-privileged.sh` around it, started with `&` from a script.
Under `run-in-user-namespace.sh` the cases pass, because the runner has a handler of its
own for SIGINT, and the tests below it start with the default action.

**Found by** the final checks of this pass. The privileged suite, started as a background
job, ended with "2 failed, 299 passed, 39 skipped". Both were SIGINT cases of
`browser/run.sh`, the only launcher that this test starts as root.

**Reproduction.** `sigint_ignored.sh` runs the test as the normal user. Started as a
background job: "6 failed, 6 passed in 34.16s", the six SIGINT cases.

**Fix.** `098d56b2`. The test gives the launcher the default action for the signal it
sends. The same run then: "12 passed in 2.26s". The launchers are unchanged. A launcher
that is started with SIGINT ignored cannot be stopped by SIGINT, like any bash script, and
SIGTERM stops it.

### Mutation results of the second pass

**The CLI.** cargo-mutants 27.1.0 with nextest, retries off, one file at a time, at
`da4852ce`. No file of the crate changed after it. 196 mutants: 127 caught, 12 timed out,
3 missed, 54 unviable.

| File | Mutants | Caught | Timed out | Missed | Unviable |
|---|---|---|---|---|---|
| `main.rs` | 37 | 34 | 0 | 0 | 3 |
| `commands.rs` | 8 | 7 | 0 | 0 | 1 |
| `input.rs` | 28 | 23 | 4 | 0 | 1 |
| `output.rs` | 4 | 0 | 0 | 0 | 4 |
| `callbacks.rs` | 5 | 2 | 0 | 0 | 3 |
| `events.rs` | 1 | 0 | 0 | 0 | 1 |
| `stalls.rs` | 32 | 20 | 6 | 0 | 6 |
| `test_audio.rs` | 22 | 18 | 2 | 1 | 1 |
| `runner.rs` | 59 | 23 | 0 | 2 | 34 |

The twelve timeouts are mutants that hang a test: a read that is tried again after every
error and a line reader that makes no progress (`input.rs`), a gate that never opens
(`stalls.rs`), and a sleep of hours between two frames (`test_audio.rs`).

The three missed mutants:

| Mutant | Reason |
|---|---|
| `test_audio.rs:59`, `>` to `>=` in `SequencedInput::read_into` | Equivalent. It adds a sleep of zero seconds for an empty frame |
| `runner.rs:284`, `\|\|` to `&&` in the reader thread of `spawn_command_dispatcher` | Equivalent in what the process does. After a failed read the thread reads once more before it ends, and the dispatcher has stopped listening by then. The thread is a plain one and does not hold the process open |
| `runner.rs:580`, the guard `telepathy.answer_call(prompt_id, accept)` replaced by `false` | Weak test in the crate, caught by the system tests. It needs a call that rings, which takes two CLIs. The CLI was built with this mutant and two scenarios ran through the user-namespace launcher of a copy of the tree: both failed with "accept_call prompt already closed" (`cli_survivor_vs_scenarios.sh`) |

**Python.** The counts are mutants, caught and left. "Caught" includes the timeouts. The
tests ran as the normal user. The first pass is given for comparison where it ran the file.

| File | Tests | Mutants | Caught | Left | First pass |
|---|---|---|---|---|---|
| `harness/process.py` | `test_cli_process.py`, `test_process.py`, `test_normalization.py`, then also `test_session.py` | 368 | 296 | 72 | 181 of 368 |
| `harness/topology.py` | `test_topology.py`, then `test_network.py` and the kernel tests of `test_topology.py` in a namespace of the user, then also `test_ordering.py` | 351 | 317 | 34 | 103 of 347 |
| `harness/namespace_runner.py` | `test_namespace_runner.py`, then also `test_user_namespace.py` in a real user namespace | 447 | 353 | 94 | 188 of 440 |
| `harness/scenario.py` | `test_scenario.py` at `08009400` | 383 | 359 | 24 | 350 of 383 |
| `system-tests/conftest.py` | `test_ordering.py`, `test_normalization.py`, `test_session.py`, one run at `eae6ceeb` | 380 | 304 | 76 | 121 of 366 |
| `harness/discovery.py` | `test_discovery.py` | 60 | 41 | 19 | 41 of 60 |
| `browser/peers.py` | four tests of `test_harness.py`, then two real browser calls of `test_browser_calls.py` | 50 | 36 | 14 | not run |
| `browser/conftest.py` | the five tests of `test_harness.py` for the fixtures and the served build, then two real browser calls of `test_browser_calls.py` | 218 | 150 | 68 | not run |
| `browser/web_app.py` | the tests of `test_harness.py` for the helpers, then its test of the fixtures, then two real browser calls | 216 | 151 | 65 | not run |
| `.github/scripts/report_flakes.py` | `test_report_flakes.py` at `ea5c32cb` | 217 | 209 | 8 | 190 of 217 |
| `.github/scripts/select_jobs.py` | `test_select_jobs.py` | 199 | 191 | 8 | 191 of 199 |
| `.github/scripts/star_history.py` | `test_star_history.py` | 280 | 189 | 91 | not run |
| `.github/scripts/smoke_web.py` | the six smoke cases of `test_startup.py` at `08009400` | 70 | 61 | 9 | not run |

**Shell.** `shmut.py` deletes one line at a time in a copy of the tree and runs
`test_namespace_runner.py` and `test_user_namespace.py` as the normal user. "Unviable" is
a script that bash no longer parses.

| Script | Lines | Caught | Unviable | Left | Before the tests of MS-TOOLING-47 and 48 |
|---|---|---|---|---|---|
| `stop-command.sh` | 32 | 11 | 14 | 7 | 5 of 28 left |
| `run-in-user-namespace.sh` | 126 | 75 | 21 | 30 | 45 of 126 left |
| `run-privileged.sh` | 73 | 48 | 13 | 12 | 28 of 73 left |
| `browser/run.sh` | 44 | 31 | 6 | 7 | 15 of 44 left |

### What is left alive

Every mutant that all stages of a file left alive, sorted by the reason. The line numbers
are those of the final tree. "Equivalent" is a change that no test could see. "Not
reached", "Not seen" and "Not tested" are gaps, and the ones that matter are also in
[Not covered in the second pass](#not-covered-in-the-second-pass).

**`harness/process.py`, 72 left.** The first stage caught 266 and the tests of `3018d0b5` 13 more. 17 mutants hang a test and count as caught.

| Mutants | Lines | Reason |
|---|---|---|
| 19 | 27, 31, 51, 62, 82 to 85, 98 to 105, 110, 112, 115 | Equivalent. Type annotations, which Python never evaluates under `from __future__ import annotations` |
| 6 | 15 to 20 | Equivalent since `623ebc21`. A command that is missing from `_UNIT_COMMANDS` is sent with `"args": {}`, which the CLI takes |
| 2 | 24, 362 | Time only. The wait after SIGKILL and after SIGTERM, one second longer |
| 12 | 121, 130 to 131, 133, 222, 258, 275, 292, 298, 311, 345, 358 | Equivalent. A `None` in place of `False`, a guard that the next line repeats, and `while True` replaced by itself |
| 4 | 199 to 201, 219 | Equivalent. Python refuses line buffering for a binary file and falls back, and the event loop reads the descriptor itself. The close in `finally` runs only for a pipe that was never connected |
| 4 | 223, 234, 283, 306 | Cosmetic. The text of an error, and a line of stderr that ends in the letter X |
| 7 | 243, 246, 248, 250 | Equivalent in the tests. `drain()` matters for a command larger than the pipe, and the lines after the reply only fetch an exception so that asyncio does not warn about it |
| 6 | 353, 356 | Equivalent. Closing a closed stdin again, and waiting for a close that the exit of the CLI completes |
| 4 | 286, 367, 381, 383 | Not seen. A wait whose result arrives in the same turn of the event loop: the exit of the process and the end of its output |
| 4 | 141, 287, 384, 391 | Equivalent. A stopped CLI that stays in the list of running ones is found stopped by `kill_leftover_cli_processes`, and a restarted CLI has no pending request |
| 4 | 417, 423 | Equivalent. The copy of the arguments equals the original unless `add_contact` changed it |

**`harness/topology.py`, 34 left.** The unit tests, which replace every command, caught 133. The tests against the kernel caught 178 of the other 218. The assertions of `3c329c39` and `test_ordering.py` caught 6 of the last 40.

| Mutants | Lines | Reason |
|---|---|---|
| 6 | 20, 94 to 95, 97, 128 to 129 | Equivalent. A dataclass flag, or an error text decoded with another error handler |
| 3 | 17, 51 | Equivalent. `ip` reads only the leading hex digits of each part of a MAC address, and a worker named `master` has no number and gets index 0 either way |
| 2 | 71, 302 | Equivalent in use. `max(1, num_clients)` differs from `max(0, …)` only for a topology without clients, and one more ping attempt changes nothing when the first one answers |
| 3 | 123 to 124 | Unreachable. `communicate()` always sets the return code, so the check for a command that did not exit cannot fire |
| 1 | 111 | Cosmetic. The separator between two conflicting routes in an error |
| 6 | 164 to 167, 420, 422 | Equivalent for one use. The lists are cleared at the start of `setup` and again in `teardown`, and the tests make a new manager for each topology |
| 1 | 214 | Equivalent. Deleting the client end of a veth pair after its gateway end has nothing left to delete |
| 9 | 338, 340, 342 | Equivalent to the kernel. `netem` shows the same state for a delay, a jitter or a loss of zero as for none, so the boundaries at zero do not show |
| 2 | 391, 402 | Not seen. Without the wait for `ip netns del` or `ip link del` the next command races the deletion. The command had finished first in every run |
| 1 | 446 | Default that no caller reaches. The discovery address of a namespace the topology does not know |

**`harness/namespace_runner.py`, 94 left.** The tests with stand-in commands caught 184. The tests in a real user namespace caught 151 of the other 263, and the tests of `2ef8f9a0` 18 of the last 112.

| Mutants | Lines | Reason |
|---|---|---|
| 12 | 49, 52, 62, 77, 91, 95, 169, 420 | Equivalent. Type annotations and the `frozen` and `slots` flags of the data classes |
| 33 | 88, 151, 158, 179, 190, 195, 200, 204, 207 to 208, 210, 213, 215, 219, 222, 225, 246, 253, 269, 277, 293, 300, 320, 328, 350 to 352, 358 to 359, 366 to 367, 385 to 386 | Cosmetic. The name of the prerequisite, or the wording, in the error of a step that no test makes fail |
| 4 | 30, 38 to 39 | Time only. The limits for a command, for the services and for a stop |
| 2 | 19 to 20 | Equivalent. The import path guard at the top of the file |
| 19 | 391 to 392, 394 to 395, 400, 402 to 403, 406, 408 | Unreachable under the launcher, which always names the run folder. The folder a runner would make for itself when it is started by hand |
| 6 | 412, 414, 441 | Not reached. A snapshot command that fails or writes to stderr, and the indent of the manifest |
| 7 | 515, 517, 534, 545, 550 | Equivalent under the launcher. Its own trap sets the exit status of an interrupted run, it always passes `--` in front of the command, and the log line is checked as a part of a line |
| 2 | 507 to 508 | Equivalent under the launcher, which exports both variables before it starts the runner |
| 1 | 484 | Equivalent. The wait after the SIGKILL only collects the exit status |
| 2 | 500 to 501 | Not seen by the stand-in services, which answer every path. A real server answers a path it does not know with a status below 500, which the probe takes as ready too |
| 1 | 537 | Weak, and loud when wrong. Without the check for the five tools a missing one fails the first probe that needs it, under the name of that probe |
| 1 | 174 | Equivalent. Only the first of two cleanup errors is reported, and one is enough to see it |
| 2 | 33, 35 | Equivalent. An interface name that changes in every command at once, and `_RELAY_ADDRESS`, which is not used |
| 2 | 113 to 114 | Not reached. The output of a command that ran into its time limit |

**`harness/scenario.py`, 24 left.** Before the tests of MS-TOOLING-49 the same run left 36. Three mutants of `load` fail three real scenarios under the user-namespace launcher (`scenario_real_mutants.py`), and three fail the assertions of `c036c59c`, each applied by hand.

| Mutants | Lines | Reason |
|---|---|---|
| 3 | 52, 85, 103 | Equivalent. Type annotations |
| 8 | 16, 139, 167, 224 | Time only. The default limits of a send, of an awaited event and of the window of `expect_absent`. A mutant that drops the limit a step names uses the default, and the tests then wait longer for the same result |
| 4 | 35, 50, 374, 376 | Cosmetic. The start of the message about a malformed scenario, and the separators in the diagnostics of a failed step |
| 5 | 145, 334, 337, 339, 351 | Equivalent. `None` in place of `False` where only the truth of the value is read |
| 1 | 157 | Equivalent. The event was found by a predicate that compares it with the same expectation, so the second comparison cannot fail |
| 1 | 173 | Equivalent while `expect_absent` names a type. A reply has no type and is skipped by the next check |
| 1 | 210 | Dead value. No caller reads what `_run_send_step` returns |
| 1 | 285 | Not reached. An actor that is restarted before it has a peer id, which no scenario and no test does |

**`system-tests/conftest.py`, 76 left.** The session tests caught 293. Five more fail the tests of `1a3d8c6c`, each applied by hand, and six fail a scenario under the user-namespace launcher (`conftest_real_mutants.py`): the three parts of the path of the CLI, its name, its key in the table of binaries, and the fixture that returns the table.

| Mutants | Lines | Reason |
|---|---|---|
| 7 | 45, 209, 298, 313, 324, 326, 357 | Equivalent. Type annotations |
| 5 | 72, 79, 86, 122, 373 | Cosmetic. The help text of an option, the text of a usage error and the time format in the name of an artifact folder |
| 5 | 24 to 25 | Equivalent. pytest has put the folder of `conftest.py` on the import path before the file runs |
| 1 | 21 | Dead code. `BUILD_SCRIPT` is not used |
| 7 | 91 to 93, 99 | Equivalent for one session per process. The two lists of failures are empty when a session starts, and the parent of the artifact folder exists |
| 8 | 104 to 105, 392 to 393, 395 | Equivalent while the seed comes from the environment. A worker inherits the variable and does not need the copy the controller sends it |
| 4 | 117, 120 to 121 | Equivalent in use. Every test takes `iteration_id` through an autouse fixture, and `--test-iterations 0` runs one iteration with or without the mutant |
| 8 | 137, 141, 177, 242, 258, 260, 308, 310 | Equivalent. A type check that holds for every value the code itself produces, or `None` for an empty list |
| 3 | 183, 189 | Equivalent. Only whether a test was rerun at all is read from the count, and a passing call is recorded once |
| 5 | 236 to 238 | Cosmetic or equivalent at the end of a session. The line that names the CLIs it killed, and a worker that writes a summary which the controller then replaces |
| 3 | 314 | Equivalent. Shuffling a list of one item |
| 7 | 422 to 423, 429, 434 to 435 | Equivalent. Another route to the same worker number, and an iteration id that only names an artifact file |
| 5 | 53, 359, 372, 375 | Equivalent. A default that is never read, `exist_ok` for a folder with a name of its own, and another negative number for a worker count that is refused |
| 8 | 71, 113, 245, 266, 388, 416 | Cosmetic. The indent of a JSON file, the delay between two attempts, a traceback behind the message about a leaked CLI, the default artifact folder, and the underscore in the list of characters that are kept, which is also what the others are replaced with |

**`harness/discovery.py`, 19 left.** Unchanged since the first pass.

| Mutants | Lines | Reason |
|---|---|---|
| 6 | 15, 27, 46 | Equivalent. The `frozen` and `slots` flags of the data classes |
| 2 | 36, 56 | Not seen by the stand-in servers of the test. Another request method, which a real server answers with a status below 500 and which so still counts as ready, and one byte more of room for the DNS reply |
| 2 | 38, 43 | Equivalent in the tests. Reading the body and closing the connection of a probe that is thrown away |
| 1 | 62 | Weak, and loud when wrong. The reply flag is read from the byte behind the right one. The DNS servers of the test and of the suite set a flag in both bytes. A server that does not would be taken as not ready, and the launcher would stop with a timeout |
| 8 | 71, 75 to 76 | Time only. The pause between two rounds of probes and the comparison at the deadline |

**`browser/peers.py`, 14 left.** The four tests caught 30, and the two calls 6 of the other 20.

| Mutants | Lines | Reason |
|---|---|---|
| 3 | 23, 51, 88 | Equivalent. Type annotations and the `frozen` flag of a data class |
| 6 | 19, 53, 63, 65, 83 | Time only. The limits and the pause of the wait for a PKARR record, and the default limit of an awaited event |
| 3 | 56, 93, 98 | Equivalent. `while True` replaced by itself, a comparison of two keys that are never equal, and `None` for an HTTP error, which is no 200 either |
| 2 | 20, 39 | Not seen by the browser tests. The DNS endpoint and the DNS origin domain of the CLI. The browser and the CLI find each other through PKARR and the relay, and the calls connected with both mutants |

**`browser/conftest.py`, 68 left.** The five tests caught 101, four of them by hanging. The two calls caught 49 of the other 117.

| Mutants | Lines | Reason |
|---|---|---|
| 6 | 25 to 26, 143, 149, 263 | Equivalent. Type annotations, the parent folder put on the import path a second time or one place later, a server thread that is joined and so needs no daemon flag, and a join of a server that has shut down |
| 3 | 188, 218, 228 | Equivalent. A browser context closes with its browser, and the browser with Playwright at the end of the fixture |
| 2 | 32, 242 | Time only. The limit for the start of a CLI and for the snapshot of a failed page |
| 8 | 38, 44, 81, 172, 174, 176, 256 | Not reached. The environment variables for the web build, the artifact folder, the discovery host, the CLI and another Chromium, with their defaults. The tests pass the two folders as options, and the runs set the host and leave the other two unset |
| 19 | 39, 46, 68 to 69, 102, 155, 205, 235 to 236, 241, 246, 307 | Cosmetic. Help texts, error texts, the name of an artifact folder, the size of the window, the indent of a JSON file, the separator between console lines and a screenshot of the visible part of the page |
| 2 | 59, 73 | Equivalent. A phase without a report is the call of a test whose setup failed, which counts as failed either way, and the artifact folder has a name of its own under a root that exists |
| 1 | 60 | Not tested. What the fixtures keep of a test that fails in its setup. The test of the fixtures fails its inner tests in the call |
| 4 | 89 to 90, 258 to 259 | Weak, and loud when wrong. The usage error for a binary that was not built. Without the check the start of the binary fails with the error of the system |
| 3 | 106 to 108 | Not reached. The scripted caller has exited by the end of the test that uses it |
| 6 | 103, 282, 285 to 286, 288 | Not seen. Without the wait for a PKARR record, for `ready` or for the manager, the next step races the CLI. The CLI was first in every run, and each command still waits for its own reply |
| 3 | 215 to 216, 219 | Equivalent in `test_app_never_starts`. The page exists when the start fails, and without the `raise` the next line fails for the app that was never made |
| 1 | 275 | Not reached by the two calls. A CLI that takes the identity of another one, which the test of a restarted contact uses |
| 3 | 280, 294, 296 | Equivalent in effect. `terminate_all` and `kill_leftover_cli_processes` each stop the CLIs the other one missed |
| 7 | 297, 300, 303 to 305 | Not tested. The file with the output of each CLI that the fixture writes for a failed test. The test of the fixtures starts no CLI, because a CLI needs the Compose services |

**`browser/web_app.py`, 65 left.** The tests against a small page caught 107, three of them by hanging. The test that goes through `launch()` caught 19 of the other 109, and the two calls 25 of the last 93.

| Mutants | Lines | Reason |
|---|---|---|
| 2 | 75, 294 | Equivalent. Type annotations |
| 15 | 10 to 12, 106, 108 to 110, 169, 200, 296, 300 | Time only. Limits, pauses and the number of attempts of a wait. Playwright takes a limit of zero as no limit, and a loop that never ends early reads the same peer id fifty times |
| 4 | 89, 125, 168, 212 | Not seen. A wait that the next step makes again: for the placeholder that is then clicked, for the row of a new contact, for the focus of a field that is typed into until it holds the text, and for the offer of a call whose button is then pressed |
| 1 | 171 | Equivalent. Without the early end the text is typed three times over itself |
| 43 | 133 to 139, 142, 146 to 148, 153 to 155, 159, 216, 242, 250, 252 | Not reached by the two calls. The helpers for a room, the sound test, a declined call, a refused microphone and a dialog press controls of the Flutter UI. The tests of `test_browser_calls.py` that use them ran in the whole browser suite and not against mutants. Against the small page of `test_harness.py` three of these lines are reached and too weakly checked: the other permissions that stay granted, and the exact match of a dialog title and of its button |

**`.github/scripts/report_flakes.py`, 8 left.** Before the tests of `ea5c32cb` 27 were left, as in the first pass.

| Mutants | Lines | Reason |
|---|---|---|
| 3 | 177, 186, 189 | Equivalent. `sys.exit(None)` is status 0 too, and the `__main__` guard |
| 1 | 81 | Equivalent. `rglob` on a path that is no folder finds nothing |
| 2 | 70 | Dead value. The failed attempts of a test that failed every retry are counted and never printed |
| 1 | 148 | Cosmetic. The empty line at the end of the summary |
| 1 | 92 | Not reached. The default for a test without a count of failed attempts, which `conftest.py` always writes |

**`.github/scripts/select_jobs.py`, 8 left.** The same eight as in the first pass.

| Mutants | Lines | Reason |
|---|---|---|
| 5 | 174, 196, 235 to 237 | Cosmetic. Three help texts, the reason `full run` and the separator in the list of jobs |
| 1 | 223 | Time only. The limit of 30 seconds for `git` |
| 2 | 54, 261 | Equivalent. The `frozen` flag of a data class and the `__main__` guard |

**`.github/scripts/star_history.py`, 91 left.** The chart is a picture in the README. The tests check how the stars are fetched, that the line rises from the first star to the last, the labels of the axis, and the cases of MS-TOOLING-38.

| Mutants | Lines | Reason |
|---|---|---|
| 10 | 14 to 15 | Cosmetic. The colours of the two themes |
| 6 | 7, 9, 94 | Not reached by the tests, which name the repository and the output folder themselves. The two defaults, and `exist_ok` for a folder the test makes new |
| 3 | 20, 28, 92 | Equivalent. `while True` replaced by itself, the `__main__` guard, and a `Z` that Python 3.11 and later read as UTC themselves |
| 42 | 11, 33, 35, 40 to 44, 47 to 48 | Cosmetic. The number of points the line is drawn through, the rounding of the axis step and the control points of the curve between two stars |
| 30 | 54, 58, 64, 71 to 73, 75 to 78, 84, 88 to 89 | Cosmetic. The place of the grid lines, of the labels and of the month lines |

**`.github/scripts/smoke_web.py`, 9 left.** The six cases caught 56, two of them by hanging. Five more fail the two cases that `71ce2a9c` added, each applied by hand (`smoke-hand-mutants.log`).

| Mutants | Lines | Reason |
|---|---|---|
| 4 | 16, 64, 69, 73 | Cosmetic. The start of two messages and the separator between the lines of an error |
| 2 | 33, 67 | Equivalent. Python waits for the server thread before it exits, and the browser closes with Playwright |
| 1 | 61 | Not tested. A page that removes the loader and never makes a view. In the test without a view the loader stays, and the wait for it fails instead |
| 2 | 76, 79 | Equivalent or not reached. The `__main__` guard, and the default name of Chrome, which the tests pass themselves |

**The shell scripts, 56 lines left.** A deleted line that leaves every test passing. The
final run left out `test_launcher_whose_services_do_not_answer_runs_no_tests`, which waits
30 seconds for the services.

| Script | Lines | Reason |
|---|---|---|
| `stop-command.sh` | 8, 20, 25, 41, 50 | Equivalent. A `local` declaration. Without it the variable is a global with the same value |
| `stop-command.sh` | 31 | Not seen. Without the last `return 1` of `job_is_running` the function trusts `kill -0` alone. Bash collects a job that has ended when the signal of its end arrives, so the zombie that `kill -0` would still find was gone in every test |
| `stop-command.sh` | 54 | Equivalent. The `wait` after the kill only collects the exit status |
| the three launchers | 56, 57 and 72 of `run-in-user-namespace.sh`, 48, 49 and 63 of `run-privileged.sh`, 32, 33 and 44 of `browser/run.sh` | Equivalent. A `local` declaration, `trap - EXIT` in a trap that bash runs once, and the `exit` at the end of the cleanup, without which the shell ends with the status it had |
| `run-in-user-namespace.sh` | 10, 11, 23, 24. `run-privileged.sh` 14, 15 | Not tested. The checks for another system than Linux and for a missing tool |
| `run-in-user-namespace.sh` | 17, 18. `run-privileged.sh` 8, 9 | Tested only as root. `test_launcher_refuses_root_before_it_runs_anything` needs root and ran under `run-privileged.sh`, and no mutated launcher ran as root |
| `run-in-user-namespace.sh` | 46. `run-privileged.sh` 42 | Equivalent. `mktemp -d` makes the folder with mode 700 |
| `run-in-user-namespace.sh` | 62, 67 | Equivalent. The shell that waits at the gate ends at SIGTERM as well, and the `wait` for `slirp4netns` only collects its status |
| `run-in-user-namespace.sh` | 85 | Equivalent. The runner sets `TELEPATHY_DISCOVERY_LOG_DIR` itself |
| `run-in-user-namespace.sh` | 88 | Equivalent. `--map-root-user` implies `--user` |
| `run-in-user-namespace.sh` | 107, 138 | Time only. Without the `break` the loop runs its ten seconds to the end |
| `run-in-user-namespace.sh` | 110, 141, 146 | Equivalent. A `wait` that only collects an exit status |
| `run-in-user-namespace.sh` | 113, 120, 143, 149 | Equivalent in the status. Without one `exit 2` the loop runs to its end or the next step fails, and the launcher still ends with status 2 |
| `run-in-user-namespace.sh` | 124 to 129 | Not seen by the stand-in for `slirp4netns`, which takes any argument. See [the arguments of `slirp4netns`](#the-arguments-of-slirp4netns): three of the six fail a real run |
| `run-in-user-namespace.sh` | 167. `browser/run.sh` 43 | Cosmetic. The line that names the artifact folder |
| `run-privileged.sh` | 79 | Equivalent. `+=` makes the array when it is missing |
| `run-privileged.sh` | 91. `browser/run.sh` 58 | Not tested. `trap - INT QUIT` in the subshell of the tests, see MS-TOOLING-48 |
| `run-privileged.sh` | 101, 102. `browser/run.sh` 56, 64 | Equivalent. The cleanup then asks a job that has ended to stop, which finds nothing. `set -e` comes before two lines that cannot fail, and without `set +e` a failing test command ends the launcher with the same status through the same cleanup |

### Interrupting the user-namespace launcher

`userns_interrupt.sh` started the real launcher as the normal user and sent one signal to
the launcher alone. The first two rows interrupt twelve room CLIs in four workers.

| Tests | Signal | Result | Left behind |
|---|---|---|---|
| Room scenarios | SIGTERM | exit 143 after 11.9 s | no CLI, `slirp4netns`, container or state folder, lock free |
| Room scenarios | SIGINT | exit 130 after 11.6 s | the same |
| A command that ignores SIGTERM and SIGINT | SIGTERM | exit 143 after 17.1 s. The runner killed it after its five seconds | the same |
| The same command, with the runner stopped by SIGSTOP | SIGTERM | exit 143 after 40.9 s, with "the tests did not stop within 30 seconds and were killed" | the same |

The first attempt at the SIGINT row was void for the reason the first pass gives for its
own: the probe started the launcher as a background job of a script, where SIGINT is
ignored. It ended with status 0 after 76 seconds, when the tests were done.

### The arguments of `slirp4netns`

The stand-in for `slirp4netns` in the tests takes any argument, so every line of that call
survived the shell mutation. `slirp_flag_mutants.sh` deleted one argument at a time in a
copy of the tree and started that launcher as the normal user with the real `unshare`,
`slirp4netns` and Compose services, with `true` as its command.

| Deleted | Result |
|---|---|
| nothing | exit 0 after 19 s |
| `--configure` | exit 2, "Slirp host route failed" |
| `--cidr=192.0.2.0/24` | exit 2, "discovery readiness timed out after 30.000s" |
| `--ready-fd 3` | exit 2, "slirp4netns did not become ready" |
| `--mtu=1500` | exit 0. 1500 is the default |
| `--enable-sandbox` | exit 0. The flag hardens the helper and changes nothing the tests can see |
| `--enable-seccomp` | exit 0, for the same reason |

No `slirp4netns` and no container was left after the seven runs.

### More probes of the scripts

The first pass left these out or could not run them. Each ran as the normal user with
stand-in tools.

| Script | Input | Result |
|---|---|---|
| `rust_builder/cargokit/run_build_tool.sh` with the real Dart and a `rustup` that records its calls | first run, unchanged run, `RUSTUP_TOOLCHAIN=1.99.1`, a toolchain that is not installed, a missing target, a failing `cargo`, a kernel file of another Dart | The tool compiles and runs. It builds with the pinned toolchain, installs a missing toolchain or target first, ends with status 1 when `cargo` fails, and compiles itself again for another Dart. `pubspec.lock` stays unchanged |
| `scripts/run-linux-debug.sh` | arguments with spaces and `$(touch pwned)`, an `XDG_RUNTIME_DIR` that cannot be written, a failing keyring, no keyring | The arguments reach `flutter run` as written and nothing is run from them. The runtime folder falls back to `~/.cache/telepathy-runtime` with mode 700. A failing keyring is ignored, as the script intends, and the status is Flutter's |
| `scripts/build-macos-installer.sh`, in a mount namespace of the normal user for `/usr/libexec/PlistBuddy` | complete, on Linux, one Rust target, no stable toolchain, a failing `xcodebuild`, no app, no executable, one architecture, a failing `hdiutil`, no `PlistBuddy` | The complete run ends with the DMG path. Each of the nine faults ends with a status other than 0 at the step that failed, and the checks before the build name what is missing |
| The `reset_tcp` rule, in two namespaces | the rule for every TCP packet, and the rule that leaves resets alone | See MS-TOOLING-37 |

### Mistakes of this pass

- A probe used `pkill -STOP -f harness/namespace_runner.py` to stop the runner of one
  launcher. The pattern also matched the mutation run of `namespace_runner.py`, whose
  command line names the file, and stopped it for about three minutes. Four mutants were
  recorded as timed out for that reason. The second stage ran them again. The probe now
  matches the full path of the runner.
- A helper script was written with a here-document inside a here-document. The outer one
  ended early, and the rest ran as commands: a copy of the system tests was extracted to
  the quarantine folder, and the scenario suite started under the user-namespace launcher
  with the CLI of the last mutant. It was stopped with SIGTERM after 26 seconds and left
  nothing. The first of these commands ran in the primary checkout, where `cargo build`
  found no manifest and did nothing. `git status` there is clean.
- Six mutants of `smoke_web.py` that were applied by hand were started without waiting
  for the one before, so for about two minutes several of them changed the same file of
  the worktree. Their results are void. The file was compared with its commit, and the
  six ran again one at a time (`smoke-hand-mutants.log`).
- The final runs of the three suites were first started as a background job of a script.
  The privileged suite failed two tests for that reason alone (MS-TOOLING-50), the
  user-namespace suite passed, and the browser suite had not started. All three then ran
  in the foreground, and only those runs are in the table of final checks.
- Two tests of the first engineer failed under the user-namespace launcher
  (MS-TOOLING-45), and a test written in this pass turned out to race two signals and was
  dropped (MS-TOOLING-48).

### Final checks of the second pass

The tree of the code is `098d56b2`. The commit after it changes only this record. pytest
ran with `-p no:rerunfailures` and nextest with `--retries 0`, so no result below
contains a rerun. No file under `rust/` changed after `da4852ce`, so the three Rust rows
hold for the final tree. Each launcher is the unmodified one, started as the normal user
in the foreground.

| Check | Command | At | Result |
|---|---|---|---|
| CLI tests, ten times | `cargo nextest run -p telepathy-cli -j 6 --retries 0 --stress-count 10` | `5f3f0bed` | 10 of 10 iterations, 56 tests each, 82 s |
| Format | `cargo fmt --manifest-path rust/Cargo.toml --all --check` | `5f3f0bed` | exit 0 |
| Clippy | `cargo clippy --manifest-path rust/Cargo.toml -p telepathy-cli --all-targets --all-features` | `5f3f0bed` | exit 0, no warning |
| Script tests | `python3 -m unittest` for each of the five test files in `.github/scripts` | `098d56b2` | 1, 6, 14, 15 and 7 tests, all OK |
| Harness tests without root | `pytest` on every `tests/test_*.py` except the two scenario files, four workers | `098d56b2` | 251 passed, 10 skipped in 44 s |
| System tests, privileged | `system-tests/run-privileged.sh … pytest system-tests/tests --test-iterations 1`, four workers | `098d56b2` | 301 passed, 39 skipped in 176 s, exit 0 |
| System tests, user namespace | `system-tests/run-in-user-namespace.sh` with the same command | `098d56b2` | 296 passed, 44 skipped in 156 s, exit 0 |
| Browser tests | `system-tests/browser/run.sh … pytest system-tests/browser` | `098d56b2` | 64 passed in 541 s, exit 0 |

- The harness tests without root leave out `test_scenarios.py` and
  `test_teardown_scenarios.py`, which need root for `ip`. Its ten skips are the tests that
  need root: six of `test_network.py`, two of `test_topology.py` and the two refusals of
  root.
- The 39 skips of the privileged suite are 38 cases of `test_namespace_runner.py` that
  start a launcher which refuses root, and the one test of the privileged wrapper that
  must start as a user. `test_network.py` and `test_user_namespace.py` ran there as root.
- Under the user-namespace launcher the tests are root of their namespace. The 44 skips
  are the same 39, and the five tests of `test_user_namespace.py`, which cannot make a
  user namespace of their own there. They ran in the row of the harness tests without
  root.
- A launcher that found the lock held by a run of another area was started again.
- The runs that were started as a background job are void, see the mistakes above and
  MS-TOOLING-50.
  Before them the privileged suite had passed at `eae6ceeb` and `08009400` (301 passed,
  39 skipped), the user-namespace suite at `08009400` (296 passed, 44 skipped) and the
  browser suite at `eae6ceeb` (62 passed in 677 s).

### Not covered in the second pass

- `run-in-user-namespace.sh` as root with the real `slirp4netns`. The refusal is tested
  with stand-in commands under `run-privileged.sh`, and no mutated launcher ran as root.
  The lines of the refusal in both launchers therefore survive the shell mutation, and
  `test_launcher_refuses_root_before_it_runs_anything` covers them by reading: it starts
  each launcher as root with a stand-in for every command and fails when one is called or
  the status is not 2.
- The checks of the launchers for a missing tool and for another system than Linux. A
  test would need a `PATH` without `/usr/bin`.
- Whether the tests get the SIGINT of a terminal themselves, see MS-TOOLING-48.
- `up.sh`, `down.sh`, `capture-discovery-logs.sh`, `build.sh`, `relay/gen-certs.sh` and
  `wait-for-discovery.py` were not mutated. They ran in every launcher run of this pass.
- `test_browser_calls.py` and `test_scenarios.py` are tests and were not mutated. The
  helpers of `web_app.py` that press a control of the Flutter UI were run against two
  of the 24 browser tests. The mutants of the helpers for a room, the sound test, a
  declined call, a refused microphone and a dialog were not run against the tests that
  use them.
- What the browser fixtures keep of a failed test that started a CLI, and of a test that
  fails in its setup. Eight mutants of `browser/conftest.py` are alive for that. A test
  of it needs the Compose services.
- A page that removes the loader and never makes a view passes `smoke_web.py` when the
  line that waits for the view is deleted. No case of the smoke tests is such a page.
- The PowerShell and macOS installer scripts beyond the probe above, the Inno Setup
  script and every platform build, as in the first pass.

## After the merge

By then `codex/msc-tooling` pointed at the merged campaign code of calls, video, audio,
rooms and tooling (`f6dd4068`). Two reviews of that code had points for this area.

| Review | Point | Answer |
|---|---|---|
| Kimi, merged code | R1, the CLI answers statuses, prompts, ends of prompts and video events at once | MS-TOOLING-51, `224e1fe7`. Video events were held since `eb0d5b72`, which the reviewed merge did not contain |
| GLM, late commits | GLM-LATE-03, a grandchild that ignores SIGTERM survives the launchers | MS-TOOLING-52, `cfbb1029` and `1204fc9c` |
| GLM, late commits | GLM-LATE-04, the stop of `slirp4netns` has no bound | MS-TOOLING-53, `cfbb1029` |
| GLM, late commits | `host-setup.md` has nothing for someone whose only account is root, and `docs/SYSTEM-TESTS.md` says that `test_user_namespace.py` runs the launcher as root | `780726b0` |
| GLM, late commits | The solution note says the launcher kills the job "with everything below it" | True since `cfbb1029`, and the note says how |

### MS-TOOLING-51: statuses, call states and prompts behind a stalled stdout

Kimi's R1. MS-TOOLING-07 had held back statistics and video events and left these.

**Mechanism.** For a frontend that has not answered, the core holds back what a peer can
repeat without end: the next session status of a peer and the next `Connected`,
`RoomJoin` or `RoomLeave` of a room, of which it keeps the latest, and a fourth accept
prompt (MS-ROOMS-14, 20 and 21, `ae3f09cf`). The CLI answered each of these callbacks as
soon as the line was in its queue. Behind a stdout that nobody reads the core so held
nothing back, and a contact that connects and leaves, a room member that joins and leaves,
or a caller that gives up and calls again filled the queue at its own pace.

**Trigger.** A CLI whose reader has stopped reading, and a contact or a room member that
repeats.

**Reproduction.** Kimi delivered 128 statuses through the handler and the forwarder with
nobody reading, and all 128 were answered and kept.
`stalled_output_holds_back_statuses_room_states_and_prompts` fails on the old handler with
"the core was told that events nobody has read were delivered".

**Why the first pass left it, and why that no longer holds.** The core then abandoned an
unanswered status of a peer for a newer one, so a status that waited in its handler could
disappear. Since `ae3f09cf` a status that the frontend got is never taken back. Only the
one that still waits in the core is replaced by a newer one, and a `Connecting` that a
dial waits for never waits. A reader that is awake can lose a status only when two more
of the same peer follow before the line of the first is written.

**Fix.** `224e1fe7`. The handler of a session status, a call state and an accept prompt
puts the line in the queue at once and answers when the writer has written it. The CLI
then holds what the core gives a frontend that sleeps, which the
[rooms record](rooms.md#what-a-peer-can-send-to-a-frontend-that-sleeps) lists.

It does not use an output turn, as chat, statistics and video events do. With a turn the
next event of a kind waits in its handler before it is queued, and the events behind it
pass it. The scenario runner takes events from a queue in order and discards the ones it
did not wait for, so a status that came out behind a call state it preceded in the core
would fail scenarios. Queued at once, the lines keep the order of the core.

**Still answered at once.** The end of a prompt, because the core emits one for each
prompt it gave: at most three wait behind the lines of their prompts, and one more for a
call that still rings. Manager states, which no peer causes. Replies follow the frontend's
own commands, and nothing in the CLI holds one up:
`an_event_nobody_has_read_delays_no_line_behind_it` queues a reply behind five unread
events.

**Checked with mutants.** Four changes to the handler, each applied by hand
(`mut_r1.py`). A status, a call state or a prompt that is answered at once fails the first
test. An event that waits for the line before it, as chat does, fails the second.

**Scenarios.** `test_scenarios.py` through `run-privileged.sh` with eight workers and
pytest's reruns off:

| Run | Result |
|---|---|
| 3 iterations | 228 passed in 201 s |
| 5 iterations, while Clippy built on the same machine | 380 passed in 335 s |
| 3 iterations with `TELEPATHY_CLI_WORKER_THREADS=1`, where the writer shares its one thread with the core | 228 passed in 205 s |

No scenario failed, so the change stays.

**Not covered.** No test runs two CLIs with a reader that has stopped. The bound rests on
the core's tests of a frontend that sleeps and on the CLI's tests of when it answers. The
browser tests, whose CLI peers wait for statuses too, did not run, because the web build
was deleted with the other build output after the second pass.

### MS-TOOLING-52: a process that the tests leave running outlives an interrupted launcher

GLM-LATE-03.

**Mechanism.** `stop_command` sent SIGTERM to the launcher's job and looked at the
processes below it only when the job still ran after the grace period. A job that ends at
the signal takes the way to its children with it. A process it had started, and that
ignores SIGTERM or never gets it, ran on after each of the three launchers had taken the
services down and ended.

**Trigger.** SIGINT or SIGTERM for a launcher whose tests have started a process that does
not end with them.

**Reproduction.** GLM's `orphan_grandchild.py`: exit 143 and "tests stopped" for each
launcher, and the subshell alive afterwards.
`test_launcher_kills_what_its_tests_leave_running` fails on the old launchers with "a
process of the tests outlived the launcher".

**Fix.** `cfbb1029`. `stop_command` notes the processes below the job before the signal,
each with its start time from `/proc`. It waits for the job and for them, and after the
grace period it kills the ones that are still the same process, with what the job has
started since if the job still runs. The start time keeps the kill from a later process
that got a noted pid. A process that has ended and that nobody has collected counts as
ended.

A process that the tests leave behind now costs an interrupted run the 30 seconds of the
grace period, and the launcher prints "the tests had to be killed after 30 seconds." It
gets the grace period because the launcher cannot tell a process that was left behind from
one that is still cleaning up.

**Also found.** The cleanup of `run-in-user-namespace.sh` made the gate file of the
namespace before it stopped the namespace. A launcher whose `slirp4netns` had failed could
so start the tests it was about to stop. The time for that was a few microseconds, and the
look at the process tree made it 20 milliseconds:
`test_namespace_launcher_whose_network_does_not_come_up_runs_no_tests` failed in two of
its four cases with "tests started" in the log. The cleanup no longer makes the gate file.
The shell that waits for it ends at SIGTERM. The second pass had sorted that line as
equivalent among the survivors of the shell mutation, which was wrong.

**Measured** with the real launcher as the normal user (`userns_interrupt.sh`):

| Tests | Signal | Result | Left behind |
|---|---|---|---|
| Room scenarios, twelve CLIs | SIGTERM | exit 143 after 12.8 s | nothing |
| The same | SIGINT | exit 130 after 12.7 s | nothing |
| A command that ignores SIGTERM and SIGINT | SIGTERM | exit 143 after 18.1 s | nothing |
| A command that ends at SIGTERM, and that has started a process in a session of its own that ignores it | SIGTERM | exit 143 after 41.9 s, with "the tests had to be killed after 30 seconds." | nothing, and that process is gone |

The first three took 11.9, 11.6 and 17.1 seconds in the second pass.

**Mutants.** `shmut.py` deleted each line of the new `stop-command.sh`. The first run left
12 of 55 lines, two of them for want of a test: the walk up the process tree, without
which only the children of the job are found, and the second look at a job that still
runs. A third came from a change by hand: a process that has ended and that nobody
collected counted as running. `1204fc9c` adds a process two levels below the tests, one
that the tests start after the signal, and a test process that inherits the processes of
the tests and does not collect them, as the first process of a container can. Each of the
three mutants fails now (`stop-hand-mutants.log`). The run at `1204fc9c` leaves 10 of
55 lines: eight `local` declarations, the last `return 1` of `job_is_running` (see
MS-TOOLING-48) and the `wait` after the kill, which only collects a status.

The same run on `run-in-user-namespace.sh` leaves 30 of 124 lines. They are the ones the
second pass lists, without the two lines that the cleanup lost, and two more: the
`sleep 0.05` in the wait for the namespace, which only makes that wait shorter, and the
`set -e` behind the wait for the tests, which no failing line follows.

One mutant by hand stays alive: a noted pid that is taken for the same process without
its start time. No run can give a later process the pid of a noted one.

**Not run.** A real `run-privileged.sh` was not interrupted. Its stop would pass the list
of this new code to `sudo kill`, and the campaign starts nothing new as root. The tests
run the same lines with a stand-in for `sudo`.

### MS-TOOLING-53: a `slirp4netns` that ignores SIGTERM holds the launcher for good

GLM-LATE-04.

**Mechanism.** The cleanup of `run-in-user-namespace.sh` sent `slirp4netns` a SIGTERM and
waited for it without a bound. Since MS-TOOLING-35 the cleanup ignores SIGINT and SIGTERM,
so only SIGKILL ended such a launcher, and the services and the state folder stayed.

**Trigger.** A `slirp4netns` that is stuck. The real one ends at SIGTERM.

**Reproduction.** GLM's `slirp_hang.py`: the launcher was still in its cleanup 15 seconds
after a SIGTERM and after a second one.
`test_namespace_launcher_kills_a_slirp4netns_that_ignores_its_signal` ran into its 30
seconds on the old launcher.

**Fix.** `cfbb1029`. The launcher stops `slirp4netns` with `stop_command`, which now takes
a name for its message: "slirp4netns had to be killed after 30 seconds." The message for
the tests changed with it, from "the tests did not stop within 30 seconds and were
killed."

### The documents for MS-TOOLING-36

`780726b0`. `host-setup.md` of the system-tests skill has a section for a machine whose
only account is root, such as a new WSL distribution or a container: both launchers refuse
root, so it makes a normal user with the Docker group and a sudoers file. `SKILL.md`
points there for that case. The four commands were not run, because they need root.
`docs/SYSTEM-TESTS.md` now says that `test_user_namespace.py` starts the launcher as the
user in both cases, through `setpriv` when pytest is root.

### Checks after the merge

pytest ran with `-p no:rerunfailures` and nextest with `--retries 0`. Each launcher was
started as the normal user in the foreground.

| Check | Command | At | Result |
|---|---|---|---|
| CLI tests, ten times | `cargo nextest run -p telepathy-cli -j 6 --retries 0 --stress-count 10` | `1204fc9c` | 10 of 10 iterations, 58 tests each, 81 s |
| Format | `cargo fmt --manifest-path rust/Cargo.toml --all --check` | `1204fc9c` | exit 0 |
| Clippy | `cargo clippy --manifest-path rust/Cargo.toml -p telepathy-cli --all-targets --all-features` | `1204fc9c` | exit 0. One warning, for the import of `room_hash` in `telepathy-core/src/internal/room/mod.rs`, which only the `flutter` feature uses. It came with the merge and is not of this area |
| Harness tests without root | `pytest` on every `tests/test_*.py` except the two scenario files, four workers | `1204fc9c` | 261 passed, 10 skipped in 48 s |
| System tests, privileged | `system-tests/run-privileged.sh … pytest system-tests/tests --test-iterations 1`, eight workers | `1204fc9c` | 304 passed, 46 skipped in 101 s, exit 0 |

The 46 skips of the privileged suite are 45 cases that start a launcher which refuses
root, and the test of the privileged wrapper that must start as a user. The ten of the
harness tests are the ones that need root. The commit after `1204fc9c` changes only the
records.

## After the coverage run

A line coverage run on the merged code (`75c4b004`) showed handlers in
`telepathy-cli/src/runner.rs` that no Rust test ran. The system tests drive the CLI in a
process of its own, so the lead compared the lines with what the scenarios send.

### MS-TOOLING-54: commands of the CLI that no test sent

**What was missing.** Checked against the scenarios, the system tests, the browser tests
and the CLI's own tests:

| Command | Sent before by |
|---|---|
| `set_deafened`, `set_input_volume_db`, `set_output_volume_db`, `set_rms_threshold_db`, `set_denoise`, `set_efficiency_mode`, `set_play_custom_ringtones`, `set_input_device`, `set_output_device` | Nothing |
| `set_muted` | One room test, which mutes before the room and checks only that the unmute is heard, and two tests of a refused value |
| `stop_session` | One browser test, as a way to make a caller disappear |
| `start_session`, `stop_session` and `start_call` for a contact the CLI does not know | Nothing. `send_chat` and the two stall commands had such a test |

The lead's note also names the reset of all sessions. `restart_manager` is sent by three
system tests, so this takes `stop_session` for the session command that was missing.

**How an effect shows in one process.** With `--capture-audio-frame-indices` the
microphone gives frame n the constant level n / 4096, and the speaker records the number
of each frame it plays. An `audio_test` runs the whole input and output path of a call
between them and reports statistics. A gain of 6.0206 dB plays frame n as 2n. A threshold
of 58 dB lies between the levels of frames 99 and 100. The first forty quiet frames pass,
because the input cuts only a silence longer than that, so frames 41 to 99 are missing.

| Command | Seen | Test in `audio_controls.rs` |
|---|---|---|
| `set_muted` | No frame is played and both levels stay 0, until the unmute | `a_muted_microphone_sends_no_frame_until_it_is_unmuted` |
| `set_deafened` | No frame is played, the input level rises and the output level stays 0, until the undeafen | `a_deafened_speaker_plays_no_frame_while_the_microphone_is_still_heard` |
| `set_rms_threshold_db` | Frames 45 to 90 are missing | `the_threshold_drops_the_frames_below_it` |
| `set_input_volume_db` | With the threshold, only 84 to 92 are missing: the gain doubles the level before the threshold sees it | `the_input_volume_is_applied_before_the_threshold` |
| `set_output_volume_db` | With the threshold, 84 to 180 are missing: the same frames are dropped and the rest play at twice their number | `the_output_volume_is_applied_after_the_threshold` |
| `set_denoise` | No frame number above 20 in a hundred frames: the suppression removes a constant level | `noise_suppression_takes_the_constant_level_out_of_the_frames` |
| `set_efficiency_mode` | A third or less of the statistics lines for 200 played frames | `efficiency_mode_reports_statistics_less_often` |
| `set_input_device`, `set_output_device` | The audio test fails with "input device not found" or "output device not found" and the name, runs again after `null`, and runs with the listed device | `an_audio_test_opens_the_devices_that_were_chosen` |
| All ten | A value of the wrong kind, or beyond a 32-bit float, is refused with the command's id | `audio_settings_refuse_a_value_of_the_wrong_kind` |
| `start_session`, `stop_session`, `start_call` | "unknown contact_id" for a contact the CLI does not know | `session_and_call_commands_refuse_a_contact_they_do_not_know` |

**What two CLIs show** (`test_scenarios.py`):

| Command | Seen | Test |
|---|---|---|
| `set_play_custom_ringtones`, `set_custom_ringtone` | `has_ringtone` in the prompt of the callee is true only while the caller sends a ringtone and the callee plays custom ones | `test_call_prompt_has_the_ringtone_only_for_a_callee_that_plays_custom_ones` |
| `stop_session` | The peer hears `Inactive`, a call is refused with "No session found for contact", and after `start_session` both are connected and a call rings again | `test_session_stopped_by_one_side_takes_no_call_until_it_is_started_again` |

**Changed to make an effect visible.**

- The host of `--capture-audio-frame-indices` opened any device, as the basic mock does,
  so no test could tell which device a command had chosen. It now opens the one device it
  lists and refuses another with the error of a real host. The device test timed out on
  the old host.
- No CLI could send a ringtone, so `has_ringtone` was false in every system test and the
  switch of the callee had nothing to show. `set_custom_ringtone` is new: the base64 of a
  SEA file, or `null`. `a_ringtone_is_the_base64_of_a_sound_the_app_can_play` checks what
  it refuses. The tests use `assets/sounds/mute.sea` of the app.

**No bug found.** Each handler calls what its name says.

**Mutants.** 23 changes to the handlers, each applied by hand (`mut_cmds.py`): a call
removed, or swapped for its neighbour, such as deafened for muted, the output for the
input volume and the output for the input device. All 23 fail a test. The 19 that one
CLI can show fail the test named for the command above. The four for the ringtone
commands and `stop_session` fail their scenario.

**Learned on the way, and written into `docs/CLI.md`.**

- The threshold of `set_rms_threshold_db` counts from one step of a 16-bit sample, so full
  scale is about 90 dB. The app's lowest setting of -16 dB cuts nothing.
- `set_denoise` applies from the next call or audio test.
- A callee shows no fourth prompt of a caller that gave up three times in a row, so the
  ringtone test makes three calls.
- The first frame after a gap can play a few numbers off, because the codec is lossy. The
  tests compare ranges of frame numbers.

**Not covered.**

- The audio settings in a call between two CLIs. A call and an audio test start the same
  input and output path.
- Real devices. The device test runs on the capture host.
- The error reply of `set_output_volume_db`, which needs a poisoned lock.
- The browser tests, which did not run.

### Checks after the coverage run

nextest ran with `--retries 0` and pytest with `-p no:rerunfailures`. The launcher was
started as the normal user in the foreground. Every run used the tree of `d110f1ef`.

| Check | Command | Result |
|---|---|---|
| CLI tests, ten times | `cargo nextest run -p telepathy-cli -j 6 --retries 0 --stress-count 10` | 10 of 10 iterations, 70 tests each, 148 s |
| The new CLI tests under load | the same with `-j 16` and `audio_controls` | 10 of 10 iterations, 12 tests each |
| Format | `cargo fmt --manifest-path rust/Cargo.toml --all --check` | exit 0 |
| Clippy | `cargo clippy --manifest-path rust/Cargo.toml -p telepathy-cli --all-targets --all-features` | exit 0, no warning |
| The two new scenarios | `system-tests/run-privileged.sh … pytest system-tests/tests/test_scenarios.py -k …`, five iterations, eight workers | 10 passed, exit 0 |
| All scenarios | the same without `-k`, one iteration | 78 passed in 90 s, exit 0 |

## On an Android emulator

Run on 2026-12-29 at `59d76927`, and again with the fixes `a31c05ba` and `75d618a0`. The device was an
emulator with Android 16 (API 36, `google_apis`, x86_64, Pixel 7 profile, 4 GB of memory, four
cores, KVM). No phone was used. The peers were `telepathy-cli --system-test-audio` processes on the
host. The emulator reaches them through its own NAT and the public relay `usw1-1`, and most calls
moved to a direct path within two seconds. The emulator's microphone and speaker carry no real sound.
Other sessions built on the host at the same time, with a load average between 4 and 110.

The app was driven with `adb` taps and read through `uiautomator`. Times are from the tap to the line
the peer printed, on the host's clock.

| Check | What was seen |
|---|---|
| Builds | The debug APK (145 MB) and the release APK (44.3 MB) build for `android-x64` and start. Cold start 11.7 s for the debug build under a load of 90, 3.3 s and 1.2 s for the release build. The release build installs over the debug build and keeps its data |
| A call placed and a call taken | The peer's prompt opens, and the call connects 0.48 s after the tap on Accept. A hang-up in the app reaches the peer after 0.19 s |
| Chat and files | A chat from the app reaches the peer after 0.15 s. A file from the peer is saved. A file picked in the system picker arrives whole |
| A room with two CLI peers | Both peers see the app's join 0.50 s after the tap, and the app shows 3/3 online |
| Block of a room member | Both peers see `RoomLeave` after 0.25 s. The blocked one sees its session end after 0.26 s, and its next dial is turned away |
| Block during a call (MS-CALLS-24) | The peer reads `CallEnded ["", true]`, a hang-up, after 0.06 s and its session ends after 0.21 s |
| Block while the call rings | The peer reads `accept_call_canceled` after 0.38 s, with its prompt open for 3.4 s by then |
| An answer that crosses a block, four tries | The peer accepted 0, 0.05, 0.15 and 0.3 s before the confirming tap. Each time it read `Connected` and then a hang-up 0.04 to 0.13 s after the tap. It never held the call for ten seconds |
| Settings, a contact and a room across the end of the process (MS-FLUTTER-70) | See [flutter.md](flutter.md#ms-flutter-70-a-phone-loses-settings-that-wait-for-the-disk). 60 rounds with the app left first, one change lost |
| The app behind the launcher in a call and in a room | [MS-TOOLING-55](#ms-tooling-55-a-call-ends-about-40-seconds-after-the-app-leaves-the-front) |
| The network away and back | The table under MS-TOOLING-55, and MS-FLUTTER-79 in [flutter.md](flutter.md) |
| A room member that starts late (MS-ROOMS-02) | The app waited alone for 106 s. The member, no contact and with the higher key, saw the app join 11.4 s after its start |
| Back button and back gesture | 14 screens each. Both close a dialog or the settings. On a form the first one closes the keyboard. On the home screen both leave the app |
| Rotation and text size | MS-FLUTTER-80 and MS-FLUTTER-81 in [flutter.md](flutter.md) |
| Names for a screen reader | 13 screens, and every node that takes a tap has a name. TalkBack itself did not run |
| Files from a peer | 17 hostile names are saved as `passwd`, `evil.txt`, `abs.txt`, `c.txt`, `linebreak.txt`, `gnp.exe`, `.hidden`, `_CON`, `dup.txt`, `dup (1).txt`, `trailing.dot`, `attachment`, `attachment (1)` and the like, all in `Android/data/<package>/files/Download/Telepathy`. Open, Share and Delete work. Of 240 files in six messages 200 wait and 40 show "Not received" |
| logcat, 1,094,813 lines | No fatal exception, native abort, JNI error or unhandled Dart exception of the app. 14 ANRs, all of system apps while the emulator booted under load. 3,326 SELinux denials for the app, all for the netlink route socket and `/sys/class/net`, which iroh's interface watch asks for |
| 120 calls in a row | 25 answered by the peer, 45 answered in the app, 50 hung up while they rang. Debug build, before and 30 s after the first 100: threads 45 and 52, file descriptors 197 and 196, PSS 379.4 MB and 382.6 MB, native heap 24.7 MB and 25.7 MB |

### MS-TOOLING-55: a call ends about 40 seconds after the app leaves the front

Bug, high. `android/app/src/main` and `lib/core/calls/mobile_call.dart`. Fixed in `041009a1`, `1c6f92f2`, `548c4fc1`, `126eb518` and `e3346226`, for
[#195](https://github.com/chanderlud/telepathy/issues/195), which describes it from the code.

**Mechanism.** The app had no foreground service. Android 15 and later block the network of an app
whose process is behind another one, a few seconds after it left. Six seconds after the launcher came to
the front the system logged `Destroyed live tcp sockets for uids={10216}` and
`App op 27 missing, silencing record`, and `dumpsys netpolicy` listed the app with
`blocked=APP_BACKGROUND`. The process kept running in state 15 and was never frozen. Its Dart side kept
answering events, as the in-app log shows.

**Trigger.** A call or room, and then the home button, another app, or the system file picker that
Attach file opens.

**What was seen before the fix.**

| The app | The peer | The app on return |
|---|---|---|
| In a call, 4 minutes behind the launcher | Path relayed after 30 s, call and session ended after about 40 s | "Call failed. The call ended unexpectedly", every contact offline |
| In a call, the file picker open for 40 s | The same, 35 s after the sockets were destroyed | The same, with the picked file attached to no call |
| In a room, 100 s behind the launcher | `RoomLeave` after 39 s. The members dial again, one every 2.7 s and one every 10 s | In the room again 2.4 s after the return |

**A trial.** `a31c05ba` ran a foreground service of the microphone type from the start of a call or room
until its end. It was taken out again when the campaign was merged, because #195 asks for more than it did,
a button to hang up and the question for notifications. What it showed holds for any such service.

**With the service of the trial.**

| The app | What was seen |
|---|---|
| In a call, 4 minutes behind the launcher, debug build | Process state 4. 4,810 chats of 200 characters at 20 a second, all acknowledged, the last one on screen at the return. The call stayed direct and its timer read 00:04:14. PSS 366.5 MB before and 369.4 MB after |
| In a room, 248 s behind the launcher, debug build | A member left and joined 91 times. 3/3 online at the return, timer 00:04:16. PSS 393.0 MB in front, 382.9 MB behind, 394.9 MB after |
| In a call, 70 s behind the launcher, release build | 400 chats. The service is in the foreground with type `0x80`. PSS 101.7 MB in the call and 103.0 MB behind |
| In a call, the file picker open for 45 s | The call stays up and the peer gets the file |

**The network away and back, with `svc wifi` and `svc data`, and with airplane mode.** Both gave the same
picture.

| The app | Gap | What was seen |
|---|---|---|
| Idle | 85 s | The peer sees the session end after 32 to 34 s. The app shows its contacts offline, also 60 s after the network is back (MS-FLUTTER-79) |
| In a call | 8 s | The call goes on. The peer reports the relay 15 s later and a direct path again after 17 to 24 s |
| In a call | 52 s | The app shows "Call failed. The call ended unexpectedly" within the gap. The peer ends the call 2.6 and 9.9 s after the network is back |
| In a room | 62 s | The app shows 1/3 online after 40 s and 3/3 online 7 s after the network is back |

**Fix.** `041009a1`, `1c6f92f2`, `548c4fc1`, `126eb518` and `e3346226` on the branch of [#195](https://github.com/chanderlud/telepathy/issues/195).

- `CallService` is a foreground service of the microphone type. Its notification names an ongoing call and
  has a Hang Up button. Android 13 and later ask before the first call whether Telepathy may show
  notifications, and the call starts whatever the answer is.
- `MobileCall` starts the service before the backend opens the microphone, while the app is on screen. A
  call that cannot get it is not started. An outgoing call fails with a dialog, and an incoming one is
  declined.
- `StateController.endOfCall` stops it. Every call and room leaves the screen through that function. Each
  call has a number of its own, so a hang-up or a stop that arrives late cannot end the next call.
- Whoever begins the ending of a call also finishes it. A start that was cancelled can settle before the
  hang-up or the block that cancelled it has returned, and used to free the screen for another call, which
  the first hang-up then ended.
- The start of the service ends with its call. An offer that ends, a hang-up and a block stop a service
  that is still starting, and the start reports that no service runs. After ten seconds without an answer
  from the system the start fails with "Call audio took too long to start. Try the call again." An answer
  that arrives later is dropped, and the stop that was sent by then ends the service it reports.
- A service belongs to the call that is current when Android creates it. If Android destroys it before its
  first command, it fails that call and frees its place. Before, the place stayed taken and every later
  start was refused as busy.
- A call that is stopped before its service got a command leaves the service alone. The service stops
  itself at its first command, or serves the next call if one has started by then. Stopped earlier, a
  service that was not created yet took the next call at its creation and cancelled it when it went.
- On an iPhone the app declares the `audio` background mode, hangs up after an interruption that iOS does
  not let it resume, and allows a Bluetooth headset. That part ran in the iOS Simulator, see below, and on
  no iPhone.

**Tests.** In `core_event_handler_test.dart`, `call_target/call_service_test.dart` and
`state_controller_announces_test.dart`: a failed start of the service never opens the microphone, a call
accepted while the service cannot start is declined, a call starts with notifications refused, refused for
good, allowed and not asked for, a hang-up from the notification ends a call and a room, a late one does not
end the next call, and a start that settles during a hang-up or block leaves the end to it. `RunnerTests`
covers the interruptions on iOS.

`mobile_call_test.dart`, `call_start_lifecycle_test.dart` and `core_event_handler_test.dart` hold the system's
answer to the start back. An offer that ends meanwhile is declined at once and the next one can be accepted.
A hang-up and a block end the start and settle the start request. The limit fails an outgoing and an incoming
call with its message. An answer that comes after a stop does not count for the next call. Five changes that
each undo one part of this were tried by hand, and each failed at least one of these tests on Android and on
iOS.

The Kotlin service has no unit test in the repository. The Android project has no unit-test source set and
no JUnit dependency, CI runs no Gradle test, and `CallService.start` needs a `MainActivity`, which loads the
native library. For `e3346226` a JUnit test ran the real `CallService` on the JVM from a scratch source set,
with Android's classes as stubs and the waiting call put in place by reflection. Its six cases are a service
destroyed before its command, an old service destroyed after the next call started, a call stopped before
its service was created, a promoted service stopped before the next call, a promoted service that Android
destroys, and a promotion that fails. Two of the six failed at `126eb518`, the second and the third, and all
six pass at `e3346226`. Four changes that each undo one part of `e3346226` failed one or two of them.

**With the fix, on the emulator.** Android 16 again, on 2026-12-29, with CLI peers. No phone was used. The
ten-minute runs used the release build. Another app, Settings, was in front, and the screen was switched
off 20 seconds later. The state of the service is from `dumpsys activity services`, read once a minute.

| The app | What was seen |
|---|---|
| In a call for 601 s, screen off, no lock screen set | The service was in the foreground with type `0x80` in every reading, and the process in state 4. The peer saw no change of the call or the session. 56 of 56 chats arrived, one every ten seconds, and the last one was on screen at the return. The timer read 00:10:12. PSS 96.5 MB in front, 97.2 to 98.9 MB behind, threads 41 to 42 |
| In a call for 603 s, locked with a PIN | The same, 56 of 56 chats, timer 00:10:16. PSS 104.4 MB in front, 104.6 to 105.8 MB behind, threads 44 |
| In a room for 603 s, locked with a PIN | The service was in the foreground in every reading. A member left and joined again nine times. At the return the app showed 3/3 online and the timer 00:10:18. PSS 101.5 MB in front, 100.5 to 104.2 MB behind. A room has no chat |
| Sound from the peer | One output stream of the app was playing in each of the 20 readings of the two calls, and two in each of the 10 of the room |
| Sound to the peer | A tone was fed to the emulator's microphone in the first 26 seconds of a call, with noise suppression off. Of the peer's level readings, 145 of 181 had sound with the app in front and 145 of 183 with Settings in front and the screen on, which is the share of time the tone was on. With the screen locked none of 181 had |
| Notifications refused | Android asked once. The call ran with the service and without a notification, and was ended in the app |
| Notifications allowed | The notification shows "Telepathy call, Ongoing call" and Hang Up. A tap on it opens the one activity of the app. Hang Up with the launcher in front ended the call at the peer 2.1 s after the tap, as a hang-up, and the service and the notification were gone |
| The peer hangs up while the launcher is in front | The service is gone within four seconds. On the return both contacts are dialed again |
| The file picker open for 50 s in a call | The call stays up, and the picked file arrives |
| A call from the peer, accepted in the app | The service and the notification start, and end with the peer's hang-up |
| A call ended 0.3 s after its start | No service is left. The peer saw its prompt open and close |
| A second call 1.3 s after the hang-up of the first | It has a service and a notification of its own |
| The home button right after the call was placed | The service had started, and the call rang at the peer |
| A phone call during a call | While the phone call rings nothing changes. 3.6 s after it is answered the peer reads the end of the call with "Audio device error", the app shows "Call failed, Microphone error", and the service is gone |
| The app swiped away from the recents during a room | Both peers see `RoomLeave` after 1.0 s. The service, the notification and the process are gone. A call after the next start works |
| The network away for 8 s in a call | The call and its timer go on. The peer reports the relay after 11.5 s and a direct path a second later |
| logcat, 964,867 lines | No crash, ANR, native abort or refused service of the app. The debug build started in 7.3 s and the release build in 3.5 s |

**With the fix, in the iOS Simulator.** An iPhone 17 with iOS 27.3, on 2026-12-29 at `ed9a6b72`, with CLI
peers over the public relay. Both cases of `RunnerTests` pass. The app was built from a copy that logs the
steps of the audio devices and puts a tone in the place of what the microphone delivers.

| The app | What was seen |
|---|---|
| In a call, Settings in front for 604 s | 202 readings in the app, one every three seconds, none with a silent microphone and one with silent playback. The longest silence at the peer was 0.6 s. Two chats arrived. The timer read 00:10:26 |
| In a room, Settings in front and the display off for 607 s | 202 readings, none with a silent microphone and six with silent playback. A member left and came back. At the return the app showed 3/3 online. Both directions were silent for 11.5 s once, see MS-ROOMS-28 |
| The audio session | Play and record with the options `0xC`. One activation and one deactivation for each call, also for a hang-up behind another app by the peer and by the app |
| An interruption that ends with leave to resume | Playback is silent and comes back, in front and behind another app |
| One that ends without it | The call is hung up and the session given back |
| Hung up while the start takes 3 s | Idle at once. No device opens |
| The offer ends while the start takes 3 s | The app is idle and shows no dialog |
| A second call while the first starts | "There is a call already active", and the first goes on. A peer that calls then is declined |
| A start that takes 13 s | "Call audio took too long to start" after ten seconds |

The Simulator cannot interrupt an app. The interruptions were posted inside the app as iOS posts them, after
which cpal and the app handled them. The delays of the start were made in the copy, because iOS answers at
once. After the display was switched on again the Simulator's pictures stayed black, those of Settings too.

The macOS app builds, and a call there starts without a question to the phone's channel.

**The start of the service, on the emulator.** Android 16, on 2026-12-30, with builds that log each step of
`CallService` and the time `MobileCall.start` waits. The numbers are counts of those log lines.

| Run | What was seen |
|---|---|
| 282 starts of the debug build | The system answered after 3.0 to 48.2 ms, 5.0 ms in the middle. 7 took longer than 20 ms |
| 50 starts of the release build, while an APK was built on the host | 3.0 to 19.6 ms, 3.8 ms in the middle |
| 100 calls, each hung up with a second tap right after the first | Every service started and was stopped by the app 18 to 391 ms later. No start was refused as busy |
| 60 starts of a room while Android was asked to stop the service in a loop | Every service got its command and was promoted first. Android destroyed it 0 to 19 ms later, and the app left the room each time. None was destroyed before its command |
| 23 starts in a build that withholds the first command, each stopped by Android after one second | The service was destroyed with its call still waiting. The call failed within a millisecond with "Could not start call audio", and the next start got its service |
| The same 11 times with the earlier `onDestroy` | The call kept waiting. The limit ended it after 10.0 s with "Call audio took too long to start" |
| 4 starts with the command withheld and no stop | The same message after 10.0 s, and no service was left |
| At `e3346226`: 20 room starts stopped in the step that asked for the service | The service was created with no call of its own, got its command, stopped itself and was gone within 27 ms. The call failed with "Could not start call audio" after 1.4 to 9.6 ms, and no start was refused as busy |
| At `e3346226`: 10 starts with the command withheld, each stopped by Android after one second | The service was destroyed with its own call waiting, and that call failed within a millisecond |
| At `e3346226`: 23 room starts, each ended in the app | Every service was promoted, stopped by the app and gone. The system answered after 3.9 to 39.4 ms |

Android sends the first command together with the creation of the service, so no stop from outside came
before it in 60 tries. The case in `126eb518` was reached only with the build that withholds the command. A
stop from the shell is refused, because the service is not exported. The stops came from the app's own user
ID through `run-as`, which a debug build allows.

The limit of ten seconds is 200 times the longest answer seen. It is also twice the five seconds after
which Android reports an app that does not respond to input.

**Review.** Kimi found both gaps in the first version of the fix: the start had no limit and no way to end
with its call, and `onDestroy` only handled a promoted service. In `126eb518` it then found that a service
without a command took any waiting call as its own, so an old service could cancel the next call. `e3346226`
fixes that. It noted that turning the phone, a second activity and a recreated process have no test that
runs.

Two orders are left, and no run produced either. Android itself would have to stop a service that it has
not created yet, and the next call would have to start before that service is created and destroyed. The
service then takes that call and fails it, with the message, and the call after it works. The app never
stops a service in that state. And a service that was created without a call, and that Android destroys
before the command of a later call, leaves that call to the limit of ten seconds.

**What the emulator could not show.** Its microphone ends about 50 seconds into every call. Its sound input
also fails as soon as the screen goes off. In the locked run the system logged
`Going to sleep due to sleep_button` at 23:39:02.128, and the emulator's audio driver logged
`pcm_readi failed with 'cannot read/write stream data: I/O error'` from 23:39:02.569 and put silence in.
Android's own record of the app's recording read "not silenced" through all of this. So the emulator shows
that the service keeps the network, the process, the playback and the microphone behind another app. That
the peer hears the user for ten minutes behind a locked screen needs a phone, which is also what #195 asks
for before it is closed.

**Left open.**

- Without a call the app still loses its network behind another app, so it cannot ring there. That
  needs a push service or a service that runs all the time, and is a decision for the owners.
- Android 15 and older versions were not run. An API 31 image was installed and not used.
- A phone call that is answered ends the call in Telepathy. What a real phone does there, and with a
  headset that is plugged in or taken out, was not seen.
- On an iPhone, AirPods that disconnected during a call ended it with "Microphone error". The stream is
  now opened again and the call moves to the earpiece. That has not run on an iPhone yet.
- The service has to be declared in the Play Console, with a video, before a release.

**Not covered on the emulator.**

- Real sound, a real radio, Doze, battery use and a second Android version.
- TalkBack's speech. The names are those of the accessibility tree.
- The settings sections in landscape. The emulator process ended four times without a line in its log,
  three times at the back button on the audio settings at twice the text size and once in landscape.
  Each time a debug build had overflow stripes on screen, and the release build passed the first of
  these steps. This looks like a fault of the emulator's renderer.
- Save to, Delete All and the prompt for an `.apk`. Open on a file without an extension showed no
  message in one try and was not followed up.
- A Flutter layout error showed its stripes but appeared neither in logcat nor in the in-app log. Where
  such an error goes on Android was not followed up.
- The toast for waiting files covers the mute, deafen and settings buttons for its six seconds, and the
  settings menu of a phone stays open over the page after a section is chosen. Both were left as they are.

## Android after #220

Run on 2026-12-30 on `codex/msc-ui`, after #220 was merged into the campaign in `96d9b0e4`. The device was an
emulator with Android 16 (API 36, `google_apis`, x86_64, 4 GB of memory, four cores, KVM). No phone was
used. The peers were `telepathy-cli --system-test-audio` processes on the host, reached through the
public relays. The Dart side of #220 is in [flutter.md](flutter.md#the-network-notice-and-form-of-220).

The builds were the release APKs of `a1b3469e` and `630a7f7f`, the debug APK of `fa3cf0e9`, and a release
build from before #220 for the upgrade and for the control of the capture. All carry version 2.11.0 and
install over each other with their data.

### MS-TOOLING-56: a change of the system's font weight ends a call

Bug, medium. `android/app/src/main/AndroidManifest.xml`. Fixed in `fa3cf0e9`. It is older than #220 and
was found while the new `onCreate` of #220 was run through a recreated activity.

**Mechanism.** Android destroys and recreates an activity for a change of configuration that its manifest
does not name. The Flutter engine belongs to the activity, so the Dart side and the call it holds end with
it. The process stays, and the app starts again in it and shows "Inactive".

**Trigger.** A call or room, and then Settings, Display, Bold text. The manifest did not name the font
weight, the grammatical gender, the colour mode, the network operator, or the kind of navigation and touch
screen.

**What was seen.** `settings put secure font_weight_adjustment 300` during a call, in the same process each
time.

| Build | The peer | The app 10 s later |
|---|---|---|
| `630a7f7f`, release | Path relayed after 5.7 s, `CallEnded ["The session was stopped", false]` after 6.8 s | "Inactive" |
| The same with #195 merged, release | `CallEnded ["", true]` after 0.1 s | "Inactive", the call service and its notification gone |
| `fa3cf0e9`, debug | No change | The timer reads 00:00:15 |
| `fa3cf0e9` with #195 merged, release | No change | The timer reads 00:00:16, the service is in the foreground, and the events log has no `onDestroy` or `onCreate` |

**Fix.** `configChanges` also names `fontWeightAdjustment`, `grammaticalGender`, `colorMode`, `mcc`, `mnc`, `navigation`
and `touchscreen`. None of them changes what Flutter draws from resources. No automated test covers the
manifest. The fix was checked on the emulator only, with the font weight. The other six values were not
changed on the device.

**Left open.** Android can still destroy the activity for a reason that the manifest cannot name, such as
"Do not keep activities" or low memory behind another app. A call would end the same way. On this image
"Do not keep activities" did not destroy the activity.

### What was run

| Check | What was seen |
|---|---|
| Upgrade from the build before #220 with a custom relay `http://relay.example.com`, a custom DNS server and a Pkarr relay `http://pkarr.example.com` | The privacy notice of #219 comes first, then the network notice with both parts and the buttons Later and Review Settings |
| The notice in landscape and portrait, at text sizes 1.0 and 2.0, and behind the launcher and back | It stays open. In landscape at 2.0 its buttons are reached by scrolling |
| Later, then the next start | The notice shows the part about skipped servers only. With `630a7f7f` it has the new text of MS-FLUTTER-84 |
| Review Settings | The form opens with both `http://` addresses and their errors. Both switches off and Save takes 9.4 s, the contacts come online, and the next start shows no notice |
| A contact that the app never saw | The app reached it over the relay 15 s after the peer started |
| A call from the app | The peer got sound in 108 of 125 samples. The app played one output track in 6 of 6 readings |
| A call to the app, accepted in the app | The peer got sound in 101 of 124 samples |
| A room with two peers | 3/3 online. One peer got sound in 124 of 124 samples, and the app played two tracks in 6 of 6 readings |
| The activity recreated without a call, by a change of the font weight before the fix | The same process ran `onCreate` three times in all. A call after it gave 99 of 125 samples, and logcat had no error. A second `initializeAndroidContext` in one process is safe |
| The process killed behind the launcher with `am kill` | A new process starts at the return. A call after it gave 99 of 125 samples |
| A custom Pkarr relay `https://discovery.invalid` | "Settings saved", with the form locked for 8 s. A new peer was not reached in 45 s. With the default relay again it was reached at once |
| logcat, 336,865 lines | No fatal exception, native abort, JNI error, "android context was not initialized" or unhandled Dart exception of the app. Six aborts of the emulator's Bluetooth service and one ANR of the Google app at boot |

A sample is one line of the peer's statistics, and it counts when its output level is above zero. The
host feeds a tone to the emulator's microphone for 12 s of each call.

### What an observer of the network sees

The emulator wrote every packet of its network card to a file (`-tcpdump`). Up to the control below it holds
200,362 packets and 63.8 MB, from 08:03 to 09:19 UTC. The emulator's Wi-Fi does not pass through that card, and 44
minutes on Wi-Fi left 181 packets. Wi-Fi was switched off at 08:47, and everything below ran on the
mobile-data interface, which is captured whole.

Inside the capture the app started and found its two contacts, reached a contact it had never seen 22 s
after the form was opened, did not reach a contact that does not exist, made a call (99 of 125 samples),
joined the room of three (3/3 online), and joined a room of two with a peer that is no contact (2/2
online after 7 s). It then ran the two rows on `https://discovery.invalid` above.

| Question | Answer from the capture |
|---|---|
| Peer IDs | None. The file was searched for the IDs of the app, six peers and the contact that does not exist, each as hex in both cases, raw bytes, z-base-32 in both cases, base32 in both cases, base64, base64url, the first 16 raw bytes and the first 26 z-base-32 characters |
| DNS questions | 30 different ones, all for A and AAAA records of server names. They are the four n0 relays, `dns.iroh.link`, `api.github.com`, hosts of Google and Android, and `discovery.invalid`. No TXT question |
| TLS over TCP | `dns.iroh.link` on port 443 (54 connections, the lookups of contacts), the four relays on port 443, `api.github.com` and three hosts of Google |
| HTTP without TLS | One request, Android's own `generate_204` check |
| TCP port 80 to the relays | 13 connections. Each is a SYN that is answered with a reset, and none carries a payload. This looks like iroh's check for a captive portal |
| QUIC | 4,507 packets have the header of a first QUIC packet, whose keys anyone can derive, and all of them were opened. They belong to 388 connections of the phone. 380 go to the four relays, with the relay's name and the protocol `/iroh-qad/0`, and 8 go to Google. None goes to a peer |
| With the Pkarr relay unreachable | 491 A and 491 AAAA questions for `discovery.invalid` in about 4.5 minutes, and no question that names a peer |

**Control.** The build from before #220 was then installed over the app and started on the same interface.
In 44 s the capture got 56 TXT questions of the form `_iroh.<z-base-32 ID>.dns.iroh.link` for the six
contacts, and the same search found their IDs 184 times. So the search finds the leak that #220 closed.

**Limits.**

- No first QUIC packet went to a peer in these runs, although calls took a direct path. So each
  handshake between peers went through a relay inside TLS, and the direct path carried only packets of
  the connection that existed. The server name of a handshake
  that goes straight to a peer was therefore not seen. GLM's review reads from the source that iroh has
  put no Peer ID there since 1.0.4.
- The search covers plain text. What the relays and `dns.iroh.link` learn inside TLS is outside it.
- An emulator on mobile data. No phone, no real Wi-Fi and no older Android version.
- The two findings of GLM's review that concern a hostile server, a redirect to `http://` (GLM-220-01)
  and a relay address that a contact publishes (GLM-220-02), were not provoked here.

### The new `onCreate` and other entry points

#220 moved the load of `telepathy_core` from an `init` block of the activity, and the setting of the
context from `JNI_OnLoad`, into `MainActivity.onCreate`, before `super.onCreate`.

- **A second call.** A recreated activity calls it again in the same process. The Rust side keeps the first
  context, and the runs above show calls with sound after it.
- **Another crate that sets the context first (GLM-220-05).** `ndk_context::initialize_android_context`
  asserts that nobody called it before. In the Android build of `telepathy_core` (`cargo tree` for
  `x86_64-linux-android`, 424 crates) `ndk-context 0.1.1` is used by cpal 0.18.2, by n0-dns-resolver 0.1.2
  through iroh-dns 1.6.0, by netdev 0.48.1 through netwatch 0.20.3, and by `telepathy_core`. cpal and netdev
  only read the context, and netdev reads it inside `catch_unwind`. The only callers that set it are our
  `android.rs` and `install_android_jni_context` of n0-dns-resolver and iroh-dns, which nothing in our code
  calls. android-activity and tao are not in the tree. So no crate sets it before us today, and nothing was
  changed. The Flutter plugins with Rust code, `super_native_extensions` and irondash, are separate shared
  libraries with their own copy of the static. Their source was not searched.
- **A start without the activity.** Nothing but `MainActivity` loads the library or sets the context now. A
  service or receiver that reaches Rust in a process where the activity never ran must do both first.
  Otherwise cpal panics with "android context was not initialized" when it opens a device.

### #195 on top of #220

The branch `fix/background-calls-195` was merged with `codex/msc-ui` in a scratch branch that
was not pushed. The one conflict was `MainActivity.kt`. It is resolved by keeping the `calls` channel of #195
and the `onCreate` of #220, and by dropping the `init` block that loaded the library.

`CallService` of #195 never calls Rust. It is not sticky and stops with the task, so Android does not
start it in a process without the activity, and a service that finds no call stops itself. The new
`onCreate` therefore needs no change for it.

| The app, release build of the merge | What was seen |
|---|---|
| In a call, 158 s behind Settings | The service is in the foreground with type `0x80` in 15 of 15 readings, process state 4, one output track in 15 of 15. The peer got sound in 882 of 1,113 samples and saw no change. 15 of 15 chats are shown at the return, and the timer reads 00:02:46. Service and notification are gone after the end |
| In a room, 158 s behind Settings | The same in 15 of 15 readings, with two tracks. The peer got sound in 1,113 of 1,113 samples. 3/3 online and 00:02:46 at the return |
| Bold text switched on during a call | MS-TOOLING-56 |

The question for notifications appeared at the first call and was allowed.

### Not covered after #220

- A phone, real Wi-Fi, a second Android version and a real microphone.
- A handshake that goes straight to a peer, as said above.
- A stored network value of another type on Android. The limit of MS-FLUTTER-82 was read from the plugin
  and not run.
- An activity that Android destroys during a call for a reason other than a change of configuration.
- A call that rings while the app is behind another one. That is still open in #195.

## After encrypted contact lookups

`96d9b0e4` brought #220 (`86808136`) into the campaign. The app and the CLI look a contact up on a
PKARR server over HTTPS and send no Peer ID in DNS, and public servers need HTTPS. This part
covers what that changed in `system-tests/`, in the docs, and on macOS and iOS.

### MS-TOOLING-80: no system test showed how a contact is looked up

**What was missing.** The harness of #220 dropped its DNS server and its test of the DNS port. The
scenarios then found contacts over PKARR, and would have found them as well with a DNS lookup
beside it. The unit tests of the endpoint watch one DNS server that they configure.

**Test.** `test_a_contact_is_looked_up_on_the_pkarr_server_alone` in `test_peer_lookup.py`
(`3496ec3f`) records every packet in the network namespace of a client while it starts and opens a
session. `harness/capture.py` reads them from an `AF_PACKET` socket and fails if the kernel dropped
one.

| Case | Expected |
|---|---|
| The contact has published | A `GET` for its record on the PKARR server, and the session connects |
| The contact has never published | The same `GET`, and the session ends `Inactive` |
| The PKARR server does not answer | Only that server is tried, and the session ends `Inactive` |

In each case no packet to another address than the PKARR server and the relay has one of the two
Peer IDs in it, as bytes, hex, z-base-32 or base32, and nothing goes to port 53. The test sends one
DNS query with the Peer ID itself and expects to find exactly that one, so a capture that sees
nothing fails.

**Checked.** With `DnsAddressLookup::n0_dns()` added to `endpoint_builder`, all three cases fail with
queries to `1.1.1.1:53`.

### MS-TOOLING-81: what was left of the DNS path

- `test_ordering.py` still set `_gateway_ips`, an attribute the topology no longer has. Removed.
- `100.64.0.1`, `192.0.2.2` and the DNS options of the CLI are gone from the harness.
- The skill for the system tests, `CONTRIBUTING.md` and `browser-tests.yml` spoke of a DNS server.
  They now say PKARR (`77385a7a`).
- `dns/config.dev.toml` keeps its `[dns]` section, and port 5300 stays taken during a run. Without
  the section `iroh-dns-server` 1.7.0 ends with "missing field \`dns\`". `docs/SYSTEM-TESTS.md` says so.

**The alias `192.168.253.1/32` on `lo`.** `run-privileged.sh` removes it when it ends and on SIGINT
and SIGTERM, which its tests check with stand-ins for `ip` and `sudo`. A wrapper killed with SIGKILL
leaves it. The next run sets it with `ip addr replace`, which accepts an address that is there, and
removes it at its end. Under `run-in-user-namespace.sh` it goes with the namespace. This is read from
the scripts and their tests, because the privileged wrapper did not run here.

### MS-TOOLING-82: the docs and the merged code

| Document | Was | Now |
|---|---|---|
| `docs/CLI.md` | Nothing about the removed options | `--dns-endpoint` and `--dns-origin-domain` fail at startup with "unknown argument". `TELEPATHY_DNS_ENDPOINT` and `TELEPATHY_DNS_ORIGIN_DOMAIN` are ignored without a message |
| `PRIVACY.md` | Installed apps up to 2.11.0 look Peer IDs up over DNS, which "Older versions" left out. Nothing about an upgrade with servers of one's own, or about a contact's relay | All three are said. The text counts on the fixes of MS-ROOMS-31 and 32 |
| `encrypted-peer-discovery-2026-12-29.md` | Nothing about an upgrade | A section on upgrades, and the new system test |
| `docs/SYSTEM-TESTS.md` | No word on the lookup test, and old counts | Both |
| `docs/BROWSER-TESTS.md` | Matches the code | Unchanged |

The rest of `docs/CLI.md` was tried on the binary with ten URLs for each option. Private and loopback
addresses and `localhost` start over http. A public name, `foo.localhost`, `169.254.1.1`,
`100.64.0.1` and `[fe80::1]` are refused.

**For the owners.**

- The policy has changed since its effective date of December 27, 2026, which is also
  `Terms.privacyVersion`. While both stay, no user gets the notice of a changed policy.
- A CLI that is set up with `TELEPATHY_DNS_ENDPOINT` alone now asks n0's server and does not say so.

### On macOS and iOS

The merged code (`3496ec3f`) as debug builds, on macOS and in an iOS 27.3 Simulator (iPhone 17). The
contacts were two CLIs on the same Mac. The PKARR server was a small one on `127.0.0.1` that prints
each request. The apps had a driver, macOS was not asked for the microphone, and the tone that
members of the room heard came from the build. All calls ran over n0's relay.

| Check | macOS | iOS |
|---|---|---|
| Start with the settings of 2.11: custom DNS, http relays, an http PKARR server | Terms, then "Network Settings Changed" with both parts. The app is online with the default servers | The same |
| Review Settings | Opens Networking with the old addresses and an error at each | The same |
| Relays off, a local PKARR address, Save | "Settings saved", and the app publishes there at once | The same |
| The next start | No notice, and the saved settings are in use | The same |
| The DNS keys | Removed after the notice | The same |
| A contact is added | One `GET` for its record, then connected | The same |
| Calls in both directions, ended by each side | 4 of 4, the app is active 0.34 to 0.39 s after the answer | 4 of 4, 0.35 to 0.74 s |
| A room of three, with one member that leaves and comes back | 3/3, 2/3, 3/3. Both heard the app in every reading | The same |
| The default servers | Not tried with a contact | Both contacts connect, and the local server gets no request |

**A trap.** `xcrun simctl spawn UDID defaults write` writes outside the container of the app. The app
reads such a value and cannot remove it, so the DNS notice came back at the next start. With the old
settings in the container it did not.

**Limits.** No packet was captured on the Mac, so the requests of the PKARR server are the only view of
the lookup there. SSH on that Mac allows no port forwarding, so the server and the contacts ran on it.
No iPhone was used, and macOS kept its profile only until the app quit, because the build is unsigned.

### Mutants of the changed harness

Each file was mutated in copies of the tree, without root. Strings inside f-strings were mutated too,
because the addresses are built that way. A timeout counts as killed.

| File | Lines | Mutants | Killed | Left |
|---|---|---|---|---|
| `harness/discovery.py` | all | 40 | 23 | 17 |
| `harness/topology.py` | 30-45, 155-180 | 29 | 26 | 3 |
| `harness/process.py` | 82-91, 142-153 | 22 | 20 | 2 |
| `conftest.py` | 270-290 | 9 | 9 | 0 |
| `harness/namespace_runner.py` | 428-444, 494-503 | 28 | 24 | 4 |
| `harness/capture.py` | all | 153 | 135 | 18 |

What is left in the first five files changes nothing a run can tell: type hints, `frozen` and `slots`,
the pause between two probes, the words of a message, the closing of a connection, lists that are
empty anyway, and the path of a probe, for which any answer below 500 counts.

In `capture.py`, 65 of the 135 were killed by `test_peer_lookup.py` in the namespace and the rest by
`test_capture.py`. Two of the packets in `test_capture.py` were too simple for that at first: their
hardware addresses were zero and nothing followed the ports (`b8194cd4`). The 18 left are sizes of buffers,
type hints, the words of a message, two forms of the same loop, and the cleanup of a capture that does
not start or is left before its end, which no test reaches.

`browser/` was read and not mutated. #220 changed only addresses and the DNS option there.

### Checks after encrypted contact lookups

As the normal user, with one iteration and `-p no:rerunfailures`.

| Check | Result |
|---|---|
| All system tests through `run-in-user-namespace.sh`, eight workers | 316 passed, 51 skipped in 98 s. The skipped ones test the two launchers |
| The tests of the harness and the launchers outside the namespace | 268 passed, 4 skipped |
| `test_network.py` as the root of a namespace of its own | 6 passed |

The second run also took in `test_blocking.py` and `test_teardown_scenarios.py`. Their eight tests need
the namespace and could not be set up there. They passed in the first run.

The browser tests did not run, because their fixtures were not touched. `run-privileged.sh` did not run,
because it needs root. No Rust or Dart code changed.

## The server URLs of the CLI (#220)

### MS-TOOLING-70: which URL is refused

The CLI passed on only the reason, "Use HTTPS unless the server is on localhost or a private IP address". It
is the same for `--relay-url` and `--pkarr-relay`, and both are often set in the environment. The message now
starts with "relay URL", "PKARR URL" or "bind address". `053c443f`,
`commands::a_server_url_that_is_refused_is_named_before_the_cli_exits`.

#220 removed the DNS options. A script that still passes `--dns-endpoint` or `--dns-origin-domain` stops with
"unknown argument", and their environment variables are ignored. `docs/CLI.md` says so now.
