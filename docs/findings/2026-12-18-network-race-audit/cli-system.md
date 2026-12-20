---
title: Network race audit — CLI and system-test findings
date: 2026-12-18
module: telepathy-cli, system-tests
tags: [race-hunt, cli, protocol, system-tests, harness, audio-test]
problem_type: race-condition
---

# Network race audit: CLI and system-test harness

Scope: the JSON protocol of `telepathy-cli` (`rust/telepathy-cli/src`,
contract in `docs/CLI.md`) and the system-test harness
(`system-tests/harness`). This scope was audited by the orchestrator.

Reproductions (all FAIL on `master` @ cbbe3e6e):

| Test | Needs |
|---|---|
| `rust/telepathy-cli/tests/cli_integration_test/` (`commands.rs`, `shutdown.rs`) | the CLI binary and an ephemeral port |
| `system-tests/tests/test_teardown_scenarios.py` | the system-test stack |
| `system-tests/tests/test_cli_process.py` (`test_race_audit_command_unanswered_when_cli_exits_settles`) | only the binary |

Each was validated against a candidate fix applied locally and reverted; the
commit contains no production or harness change.

## Summary

| ID | Status | Where | What happens | Reproducing tests |
|---|---|---|---|---|
| cli-1 | Confirmed, two public surfaces | `runner.rs:135` command loop, `:481` `Command::AudioTest` | `audio_test` runs inside the sequential command loop until an `end_call` reaches the backend, so the `end_call`, `shutdown` and Ctrl-C sent while it runs are never handled | `race_audit_cli_audio_test_blocks_end_call_and_shutdown`, `race_audit_cli_sigint_is_ignored_while_audio_test_runs`, `test_race_audit_end_call_stops_audio_test_and_shutdown_exits` |
| sys-1 | Confirmed | `harness/process.py:155` `_drain_stdout`, `:90` `send` | a CLI that exits with a command outstanding leaves the sender of that command pending forever, so a test that awaits `send()` hangs until the job timeout | `test_race_audit_command_unanswered_when_cli_exits_settles` |

facade-2 has its CLI surface in this suite too
(`race_audit_cli_restart_manager_before_first_start_never_answers`); see
[facade.md](facade.md).

## cli-1: `audio_test` blocks every later command, including `shutdown`

**Status: Confirmed.**

### Where

- `rust/telepathy-cli/src/runner.rs:135`: the command loop awaits
  `handle_command(..)` inline. `docs/CLI.md` documents the rule: "Commands run
  one at a time in arrival order", with three control commands as the only
  exceptions.
- `rust/telepathy-cli/src/runner.rs:481`: `Command::AudioTest` awaits
  `telepathy.audio_test()`, documented in `internal.rs` as "Blocks while an
  audio test is running". The test ends when `end_call` notifies it, when a
  stream fails, or when the runtime is replaced.
- `docs/CLI.md` lists `audio_test` with no caveat, and `end_call` is the
  documented way to stop it.

### Mechanism

The only command that can finish the audio test is itself a command, and the
loop that must run it is parked inside the audio test. Nothing queued behind
it is ever read: not `end_call`, not `shutdown`, not stdin closing. The loop
is also the only place `tokio::signal::ctrl_c()` is polled, and installing
that handler replaced the default SIGINT termination, so Ctrl-C is ignored
for as long as the test runs.

### Trigger

1. A ready CLI is sent `audio_test`; the loopback starts and statistics
   flow.
2. The frontend sends `end_call` (to stop the test), `shutdown`, or presses
   Ctrl-C.

### Symptom

The process never acknowledges anything again and never exits; it has to be
killed. For a person running the CLI by hand the mic stays open in loopback
until the process is killed.

### Reproduction

| Test | Failure |
|---|---|
| `race_audit_cli_audio_test_blocks_end_call_and_shutdown` | `BUG cli-1: the end_call and shutdown sent while audio_test ran were never processed, because audio_test blocks the sequential command loop; exit=None acks=[]` |
| `race_audit_cli_sigint_is_ignored_while_audio_test_runs` | `BUG cli-1: SIGINT was ignored while audio_test ran; the command loop is parked inside audio_test() and never polls ctrl_c(); exit=None` |
| `test_race_audit_end_call_stops_audio_test_and_shutdown_exits` (system) | `BUG cli-1: the end_call and shutdown sent while audio_test ran were never acknowledged within 10s, ... acknowledged={'end_call': False, 'shutdown': False, 'audio_test': False}` |

Each test first waits for a `statistics` event, so the loopback is
observably running before `end_call` is sent. An `audio_test` that fails to
start fails the test as a harness error instead.

### Fix direction

Dispatch the audio test the way `join_room` with `wait: false` is dispatched:
ack at dispatch and report the outcome when it ends, keeping an abort handle so
exit does not wait on it. A detached task must not keep a clone of the output
sender alive: `run_with_host` already aborts the dispatcher for that reason
(`runner.rs:155`). Alternatively answer `end_call` and `shutdown` in the
dispatcher as control commands, and document the change in `docs/CLI.md`.

### Validated against a candidate fix

Candidate: `audio_test` spawned as a task that sends its own ack; the task is
aborted and awaited after the loop. All three CLI process tests and the system
test pass. A first candidate without the abort left the SIGINT test red: the
writer waited on the task's sender clone. Reverted.

## sys-1: a command the CLI never answers leaves its sender pending forever

**Status: Confirmed.**

### Where

- `system-tests/harness/process.py:155` `_drain_stdout`: at EOF the reader
  returns without settling `self._pending`.
- `system-tests/harness/process.py:90` `send`: awaits the pending future with
  no bound. Only `terminate()` (`:187`) and `crash()` (`:219`) settle pending
  senders, and a test only reaches them in teardown.
- No test-level timeout exists: `system-tests/requirements.txt` has no
  pytest-timeout and `conftest.py` sets none; the job stops at
  `timeout-minutes: 40`.

### Mechanism

Pending commands are keyed by request id and resolved only by an `ack` or
`result` line. When the process exits first, nothing resolves them. Scenario
steps are protected by `send_timeout`, but the helpers are not: the
`cli_pair` fixture, `_set_identity`, `_add_contact`, `_start_call_and_wait_connected`
and the room helpers all await `send()` directly.

### Trigger

The CLI exits with a command outstanding: a crash during fixture setup, or a
command queued behind `shutdown` (the loop breaks on shutdown and the
dispatcher is aborted with the queue unprocessed).

### Symptom

The test hangs until the job timeout instead of failing with the exit code,
and because failure artifacts are written when the test finishes, the run
produces no `debug.json` for the hung test.

### Reproduction

`test_race_audit_command_unanswered_when_cli_exits_settles` sends `shutdown`
and `list_devices` back to back and requires both senders to settle:

`BUG sys-1: the CLI exited with a command unanswered and left the sender of that command pending forever; a test that awaits send() directly hangs until the job timeout instead of failing with the exit (exit code 0)`

It runs without network namespaces and without root.

### Fix direction

At EOF in `_drain_stdout`, fail every pending sender with an error naming the
exit and push a sentinel into `_events` so `expect_event` fails at once even
when the exit code is not reaped yet. Consider a per-test timeout as well, so
a hung await fails inside the run whatever its cause.

### Validated against a candidate fix

Candidate: at EOF, `set_exception(RuntimeError("CLI process exited before
answering"))` on each pending sender. The test passes in 0.3 s. Reverted.

## Resolution

Phase 8 dispatches `audio_test` in the background and reports its completion as
`audio_test_result`. The sequential loop stays available for `end_call` and
`shutdown`, and SIGINT can interrupt any command. The two cli-1 reproductions
in `cli_integration_test/commands.rs` and `test_race_audit_end_call_stops_audio_test_and_shutdown_exits`
cover the original failures. `audio_test_acks_dispatch_and_reports_completion`
checks the reply contract and `sigint_interrupts_shutdown_while_audio_input_is_parked`
covers interruption during the shutdown arm (C21).

For sys-1, stdout EOF fails unanswered commands in `CliProcess`.
`test_race_audit_command_unanswered_when_cli_exits_settles` checks that the sender
settles. Each pytest attempt also has a 240-second signal timeout.

## Stall kinds added for this audit

Findings of other scopes could not be reached from the system suite because
the CLI could not park their callbacks. `telepathy-cli` gained three stall
kinds for that purpose (`rust/telepathy-cli/src/stalls.rs`, `docs/CLI.md`); nothing
is stalled unless a scenario arms one.

| Kind | Parks | Used by |
|---|---|---|
| `call_ended` | the terminal `call_state` `CallEnded` delivery only; every other call state is delivered at once | `test_race_audit_shutdown_acked_while_call_ended_callback_is_parked` (session-3, room-media-1) |
| `statistics` | the statistics callback | `test_race_audit_call_teardown_not_pinned_by_parked_statistics_post` (call-video-1) |
| `message_received` | the chat `message_received` callback | `test_race_audit_call_controller_not_pinned_by_parked_chat_delivery` (call-video-2-1) |

Both scenarios failed 3/3 attempts on `cbbe3e6e` and pass with the candidate
fixes recorded in [session.md](session.md) and [call-video.md](call-video.md).

## Investigated and ruled out

- `cancel_join` sends no `join_room_result` for the aborted join: documented
  in `docs/CLI.md`.
- A detached join whose command id repeats an in-flight one overwrites its
  abort handle, and the earlier task's completion removes the newer handle.
  It needs a frontend that reuses ids; only `cancel_join` without
  `request_id` can then cancel the newer join. Left as a note for the
  protocol doc.
- Output ordering: acks and events share one unbounded channel and one writer,
  so the order is total; an event raised during a command may precede or
  follow that command's ack because the forwarder is its own task. The
  harness matches on content, not position.
- `start_call` parks the loop while a direct attempt can still publish a
  session, because the CLI passes no start operation; the wait ends with the
  attempt's connect timeout. Bounded, and the app cancels its own operation.
- Events raised after `shutdown` returned: the forwarder is stopped and
  drained before the writer ends, so events already queued are written; later
  ones are dropped, which is the documented shutdown contract.
- `accept_call` for a prompt the core already cancelled answers with an error
  ack, as documented.

