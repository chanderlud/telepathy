---
title: Network race audit — CLI and system-test harness, second wave
date: 2026-12-18
module: telepathy-cli, system-tests
tags: [race-hunt, cli, protocol, system-tests, harness]
problem_type: race-condition
---

# Network race audit: CLI and system-test harness, second wave

Scope: `rust/telepathy-cli/src` (contract in `docs/CLI.md`) and the
system-test harness (`system-tests/conftest.py`, `system-tests/harness`,
`system-tests/tests/test_scenarios.py`; contract in `docs/SYSTEM-TESTS.md`),
audited after the first wave recorded in
[cli-system.md](cli-system.md). Everything there is treated as reported.

Reproductions (all FAIL on `codex/network-race-audit` @ `30bf034a`):

| Test | Needs |
|---|---|
| `rust/telepathy-cli/tests/cli_integration_test/commands.rs` | the CLI binary |
| `system-tests/tests/test_cli_process.py` | the CLI binary and the system-test stack; none of the four tests needs a network namespace |

Each was validated against a candidate fix applied locally and reverted; the
commit contains no production or harness change.

```sh
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy-cli --test cli_integration_test -E 'test(race_audit_cli_2)' --no-fail-fast
bash system-tests/build.sh
SYSTEM_TEST_ARTIFACTS_DIR=/tmp/telepathy-system-tests-artifacts/wave2 \
  system-tests/run-privileged.sh <venv>/bin/python -m pytest \
  system-tests/tests/test_cli_process.py -k race_audit --test-iterations 1 --save-artifacts failures
```

The system run used `run-privileged.sh`, as the first wave did: the
unprivileged runner cannot start in this workspace. Run directories:
`run-fmQGHN` (four failures), `run-ejcAtX` (the scenario test alone, after
its setup was fixed to leave the `ready` event for the scenario),
`run-gkbNEy` (four passes with both candidate fixes). No container or
loopback alias was left behind by any of them.

## Summary

| ID | Status | Where | What happens | Reproducing tests |
|---|---|---|---|---|
| cli-2-1 | Confirmed | `runner.rs` `spawn_command_dispatcher`, `Err(err) => send_event(Event::Error { id: None, .. })` | a command whose envelope carries an id but fails to deserialize is answered only by an `error` event with `id: null`; nothing on stdout names the request, so a frontend awaiting the reply never gets one | `race_audit_cli_2_malformed_command_is_never_answered_by_id`; system `test_race_audit_malformed_command_is_answered_by_id`, `test_race_audit_scenario_malformed_command_is_answered_by_id` |
| sys-2-1 | Confirmed | `harness/process.py` `expect_event` `_next_match` | `expect_event` raises as soon as `returncode` is set, before stdout is drained and even when the matching event is already queued, so an event the CLI wrote before exiting cannot be observed after `wait_exit` | system `test_race_audit_events_emitted_before_exit_stay_observable` |
| sys-2-2 | Confirmed | `harness/process.py` `send` `self._pending[request_id] = fut` | a second command sent with an id that is still in flight replaces the first sender's future; the first `send()` is never settled, not even by `terminate()`, so a test awaiting it hangs until the job timeout | system `test_race_audit_duplicate_request_id_settles_both_senders` |

## cli-2-1: a malformed command is never answered by its request id

**Status: Confirmed.**

### Where

- `rust/telepathy-cli/src/runner.rs`, `spawn_command_dispatcher`: the
  `Err(err)` arm of `serde_json::from_str::<Envelope>(&line)` emits
  `Event::Error { id: None, message: "invalid command JSON: ..; line=.." }`
  and nothing else.
- `docs/CLI.md` documents the shape: "`error`: Emitted for parse errors ...
  `id` is `null` for protocol-level errors", and `Lifecycle` step 4:
  "CLI emits an `ack` for most requests".
- `system-tests/harness/process.py:90` `send` resolves a command only on
  an `ack` or `result` line with its id.

### Mechanism

The dispatcher validates the whole envelope in one `serde_json::from_str`.
Any mismatch (a missing required field such as `send_chat`'s
`attachments`, a mistyped argument, an unknown `cmd`) drops the request id
that was present in the line. Every other rejection at this layer carries the
id: `set_identity` with bad base64, an unknown `contact_id`, `cancel_join`
with nothing in flight and `accept_call` for an unknown prompt all answer
`{"kind":"ack","id":..,"ok":false}`. Only a deserialize failure is
uncorrelatable. The frontend's pending map is keyed by id, so the reply it
waits for never exists: a scenario step fails only at its `send_timeout`
(20 s), and the helpers in `test_scenarios.py` (`_set_identity`,
`_add_contact`, `_start_call_and_wait_connected`, the room helpers) await
`send()` with no bound and hang until the job timeout, the same symptom
sys-1 has for a CLI that exits.

### Trigger

Send any envelope whose `id` is a string and whose command does not
deserialize, for example `{"id":"chat-1","cmd":"send_chat","args":{"contact_id":"bob","text":"hi"}}`.

### Symptom

One `error` event with `id: null`; no line carrying `chat-1` is ever
written. A frontend that awaits the reply to `chat-1` waits forever.

### Reproduction

| Test | Failure |
|---|---|
| `race_audit_cli_2_malformed_command_is_never_answered_by_id` | `BUG cli-2-1: a malformed command is never answered by its request id; expected an ack (ok:false) or a result carrying the id for every command that carries one, observed only error events with id null for ["chat-1", "muted-1", "unknown-1"]; answered=[]` |
| `test_race_audit_malformed_command_is_answered_by_id` (system) | `BUG cli-2-1: a malformed command (send_chat without attachments) was never answered by its request id within 5s, so a frontend awaiting send() hangs; expected an ack with id chat-1 and ok false, observed only uncorrelated error events: [...]` |
| `test_race_audit_scenario_malformed_command_is_answered_by_id` (system) | `BUG cli-2-1: the scenario step for a malformed command timed out waiting for its reply ... send command timed out for actor 'alice' after 5.0s` |

The Rust test sends three malformed commands (missing field, mistyped
argument, unknown command) and requires each id to be answered within 5 s.
Attempts failed on the audited code: Rust 15/15 (three `nextest` runs, five
attempts each); system 3/3 for each of the two tests (one attempt plus the
two reruns `SYSTEM_TEST_RERUNS` adds).

### Fix direction

Read the id before validating the command: parse the line as
`serde_json::Value`, take `id` when it is a string, then deserialize the
envelope. On failure with an id, answer `send_ack_err(id, "invalid command: ..")`
and keep the `id: null` error event for lines with no usable id. Update the
`error` section of `docs/CLI.md` accordingly.

### Validated against a candidate fix

Candidate: the dispatcher parses `Value` first, extracts `id`, and answers a
failed ack with that id on a deserialize error. The Rust test passes (with its
shutdown and exit), the rest of the CLI suite is unchanged with it (19 passed;
the three failures are the first wave's red-by-design tests), and the two
system tests pass. Reverted.

## sys-2-1: `expect_event` fails on exit before stdout is drained

**Status: Confirmed.**

### Where

- `system-tests/harness/process.py:111` `expect_event`, inner
  `_next_match` (`:116`): `if self._proc.returncode is not None: raise RuntimeError(..)`
  is checked before every `_events.get()`.
- `returncode` is set by asyncio's child watcher when the process is reaped;
  `_drain_stdout` keeps reading the pipe until EOF afterwards.
- `wait_exit` (`:132`) waits only for `_proc.wait()`, so it returns with the
  same hazard; `stdout_lines()` read right after it can miss trailing lines.

### Mechanism

The exit code and the end of stdout are two independent observations. The
child watcher sets `returncode` from a `SIGCHLD` in its own thread; the
stdout reader task is scheduled by the event loop and may still have lines
in the pipe, or may already have queued the event. `expect_event` checks
only the exit code and raises before looking at the queue, so a test that
waits for the CLI to exit and then inspects what it emitted gets
`RuntimeError("CLI process exited with code 0")` whether or not the event
exists. The event is lost to the test even though it is in `_events`.

### Trigger

`await cli.send({"cmd": "shutdown"})`, then `await cli.wait_exit(..)`, then
`await cli.expect_event(..)` for any event the CLI wrote before exiting.

### Symptom

`RuntimeError: CLI process exited with code 0` from `expect_event` while the
matching event is queued, so a correct CLI looks broken and the diagnostics
print a transcript that contains the event.

### Reproduction

`test_race_audit_events_emitted_before_exit_stay_observable` starts a
manager, shuts down, waits for the exit, and asks for the
`manager_active(Stopped)` event the CLI wrote before the ack:

`BUG sys-2-1: expect_event raised as soon as the exit code was reaped (CLI process exited with code 0); the manager_active(Stopped) event the CLI wrote before exiting could not be observed (exit code 0)`

It runs without network namespaces and without root.
Attempts failed on the audited code: 3/3 (one attempt plus two reruns).

### Fix direction

In `_next_match`, when `returncode` is set, await the stdout task (EOF) and
drain `_events` before raising; raise only when no queued event matches. Let
`wait_exit` await the stdout task as well so `stdout_lines()` is complete
when it returns.

### Validated against a candidate fix

Candidate: on exit, await `_stdout_task` (suppressing its cancellation), then
serve matching events from the queue and raise only when it is empty. The
test passes. Reverted.

## sys-2-2: a duplicate request id orphans the first sender

**Status: Confirmed.**

### Where

- `system-tests/harness/process.py:90` `send`, `:104`:
  `self._pending[request_id] = fut` replaces any future already pending under
  that id without settling it.
- `terminate` (`:187`) and `crash` (`:219`) settle `self._pending.values()`;
  the replaced future is no longer in the map, so nothing ever settles it.

### Mechanism

Pending commands are keyed by request id and the map is written without
checking for an existing entry. With two commands in flight under one id,
the CLI answers twice but only the second future is reachable; the first
`send()` awaits a future that nobody holds. The CLI handles duplicate ids
correctly (two acks with the same id); the harness loses one.

### Trigger

Two `send()` calls with the same explicit `id` before the first is answered,
for example `asyncio.gather(cli.send({"id": "dup-1", ..}), cli.send({"id": "dup-1", ..}))`.

### Symptom

The first `send()` never returns; a test awaiting it hangs until the job
timeout, and teardown cannot settle it.

### Reproduction

`test_race_audit_duplicate_request_id_settles_both_senders` sends two
`list_devices` with id `dup-1` and requires both senders to settle within 5 s:

`BUG sys-2-2: two commands sent with the same request id left the first sender pending forever (settled=1/2); the second send() overwrote the pending future in CliProcess._pending, so a test awaiting it hangs until the job timeout`

Attempts failed on the audited code: 3/3 (one attempt plus two reruns).

### Fix direction

Reject the second command in `send()` with a `ValueError` naming the id
(`docs/CLI.md` already requires unique ids), or settle the previous future
with an error before replacing it.

### Validated against a candidate fix

Candidate: `send()` raises `ValueError` when the id is already pending. The
test passes (both senders settle: one with a result, one with the error).
Reverted.

## Resolution

Phase 8 extracts a string request id before validating the command and sends
a failed ack for malformed commands with an id. The regressions are
`race_audit_cli_2_malformed_command_is_never_answered_by_id` and
`test_race_audit_scenario_malformed_command_is_answered_by_id`.

For sys-2-1, `expect_event` consumes queued events through stdout EOF, and
`wait_exit`, `terminate` and `crash` wait for the stdout reader.
`test_race_audit_events_emitted_before_exit_stay_observable` and
`test_terminate_keeps_trailing_stdout` (C22) cover the end of the stream.
For sys-2-2, `send` rejects an in-flight duplicate and releases its request id
in `finally`. The audit's duplicate-sender regression remains, and
`test_pending_request_id_is_rejected` and
`test_cancelled_sender_frees_its_request_id` (C22) check the two contracts.

## Suspected, not reproduced

- `accept_call` acked `ok:true` for a prompt the core already declined. The
  core's accept-handle task (`native.rs` `get_accept_handle`) selects
  `cancel.notified()` and `response_rx` without bias; if the caller hangs up
  and the callee answers within the same poll, the `notified()` arm may win
  and return `false` while the CLI's `response_tx.send(accept)` still
  succeeded (the receiver is dropped only when the task returns). The CLI
  then acks `ok:true`, the prompt task finds its entry already removed by
  `accept_call` and emits no `accept_call_canceled`, and the frontend is left
  believing it accepted a call that was declined. Blocking the reproduction:
  nothing in the CLI can hold the core's select between the two ready
  branches, and the window between `cancel_tx.send(true)` and the prompt
  task's `remove` is a few microseconds. The core side belongs to the session
  scope; the CLI side would be fixed by answering `accept_call` from the
  prompt task instead of the command loop, so the cancel and the answer are
  decided in one place.

## Investigated and ruled out

- `release_callback` racing a park: `parked_gate` returns the gate and `wait`
  subscribes to a watch whose value `release` already set, so a release that
  lands between the two returns the callback at once; a callback arriving
  after the release finds no gate. The blocking audio path checks `released`
  under the condvar mutex. No lost wakeup.
- `accept_call` racing `accept_call_canceled`: whichever removes the prompt
  first wins; the loser answers "prompt already closed" or emits no cancel
  event, and the frontend learns the prompt is closed either way. The prompt
  entry is removed by `accept_call` on the answer path, so the task's
  `changed()` error on sender drop leaks nothing.
- `cancel_join` racing a completing join: once `join_room` returns, the task
  reaches its registry removal and `join_room_result` without a yield point,
  so an abort lands either inside the call (documented) or after the report
  ("no join_room in flight").
- `shutdown` while a detached join is parked in `audio_input_open`: the core
  cancels the unpublished join without joining it, so `shutdown` returns and
  the loop's `release_all` lets the parked call return; the process exits
  after the ack (checked by hand with the built binary).
- stdin closing while a bounded command runs: the dispatcher releases stalls
  at EOF and the loop shuts the backend down once the command returns. A
  command that never returns (`restart_manager` before the first start,
  runtime-1) defeats this too, but that is the surface already recorded under
  facade-2 / runtime-1.
- Two `shutdown` commands: the first is acked and the loop breaks; the second
  is one of the unanswered commands sys-1 already describes.
- `SYSTEM_TEST_ORDER_SEED`: each xdist worker shuffles an identical
  collection with the same seed; the controller forwards its seed through
  `workerinput`, and `--dist loadgroup` keeps each group on one worker in
  collection order. No test relies on cross-worker ordering.
- `TopologyManager.teardown` and the fixture `finally` blocks: every
  namespace, veth and FORWARD rule is recorded before it is created or
  cleaned by name at the next setup; `cli_pair` terminates both processes
  before `topology` tears down. A hung test (sys-1, sys-2-2) is the one way
  resources stay behind, because the job timeout kills the worker before the
  `finally` blocks run.

