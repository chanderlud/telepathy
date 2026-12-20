---
title: Network race audit — facade findings
date: 2026-12-18
module: telepathy-core
tags: [race-hunt, facade, runtime-intent, manager, contact-removal, readiness]
problem_type: race-condition
---

# Network race audit: facade scope

Scope: flows that cross owner boundaries through `TelepathyHandle`
(`rust/telepathy-core/src/internal.rs`), where no single owner sees the whole
sequence: `stop_session`, `restart_manager`, `prepare_identity_switch` /
`commit`, `end_call`, `audio_test`, `shutdown`, and the way `telepathy-cli`
drives them.

Reproductions (all FAIL on `master` @ cbbe3e6e):

| Test | Surface |
|---|---|
| `core_integration_test/contact_removal.rs` (facade-1) and `runtime/identity_switch.rs` (facade-2) | Rust API, two real peers over a shared relay |
| `telepathy-cli/tests/cli_integration_test/commands.rs` | the CLI process over stdio |
| `system-tests/scenarios/call_survives_removing_bystander_contact.yaml` | two CLIs in network namespaces, through relay and DNS |

Each was validated against a candidate fix applied locally and reverted; the
commit contains no production change.

## Summary

| ID | Status | Where | What happens | Reproducing tests |
|---|---|---|---|---|
| facade-1 | Confirmed. Same defect as flutter-ux `ux-2`. | `internal.rs:421` `stop_session`; `runtime/intent.rs:159` `remove_desired_contact_infallible` | deleting any contact replaces the whole desired runtime, which tears down every session and ends a call with a different peer | `race_audit_facade_removing_bystander_contact_ends_active_call`; `test_race_audit_removing_bystander_contact_keeps_active_call` |
| facade-2 | Same root cause as runtime `runtime-1`; this scope adds two of its three public surfaces | `runtime/intent.rs:359` `PreparedIdentitySwitch::commit`; `runner.rs:404` `RestartManager` | readiness waits with no bound: on a handle whose manager is not running they never return; `commit` holds the session gate and the call slot while it waits, and a stuck `restart_manager` pins every later CLI command | `race_audit_facade_identity_switch_commit_before_first_start_never_returns`; `race_audit_cli_restart_manager_before_first_start_never_answers` |

## facade-1: removing a contact ends a call with a different peer

**Status: Confirmed.**

### Where

- `rust/telepathy-core/src/internal.rs:421` `stop_session`, documented as
  "Stops a specific session (called when a contact is deleted)".
- `rust/telepathy-core/src/internal/runtime/intent.rs:159`
  `remove_desired_contact_infallible`: removes the peer from the desired
  contacts and calls `advance` (`:131`), which cancels the live iteration's
  token, bumps the revision and sets readiness back to `Pending`.
- `rust/telepathy-core/src/internal/runtime/manager/iteration.rs:287`
  `Iteration::drain`: `directory.drain()` (`:296`) detaches and signals
  **every** session of the iteration.
- `lib/widgets/contacts/contact_widget.dart:48` `_isCallTarget`, used at
  `:91` and `:100` to lock deletion only for the active or pending call
  target; `:107-108` then calls `removeContact` and `stopSession`.
- `rust/telepathy-cli/src/runner.rs:392` `RemoveContact { stop_session: true }`.

### Mechanism

Removing one contact is implemented as a runtime replacement. The manager
iteration that owns every session is cancelled and drained, so the session
carrying a call with an unrelated peer is torn down as well. The facade guards
the equivalent operation elsewhere: `restart_manager` (`:386`) refuses with
`ManagerRestartDuringCall` whenever the call slot is not idle. `stop_session`
performs the same replacement without that guard.

### Trigger

1. A is in a connected call with B. C is any other saved contact (offline in
   the reproduction, the usual reason to delete one).
2. A deletes C: the contact editor passes `_isCallTarget` for C and calls
   `stopSession(C)`.
3. The revision advances, the iteration drains, and A's call controller
   reports `CallEnded("The session was stopped")`. B's call ends with the
   empty goodbye (`CallEnded("", remote)`).

### Symptom

Deleting a contact hangs up the user. The call screen closes with "The session
was stopped" while the deleted contact was not on the call.

### Reproduction

- `race_audit_facade_removing_bystander_contact_ends_active_call`:
  `BUG facade-1: deleting bystander contact C ended the active call with B; expected the call to stay connected: client_a=Some((1, "The session was stopped", false)) client_b=Some((1, "", true)) slot=CallSlotSnapshot { state: Idle, direct_peer: None, generation: 1 }`
- `test_race_audit_removing_bystander_contact_keeps_active_call` (system):
  `BUG facade-1: deleting the offline bystander ended the active call; ... unexpected event for actor 'alice': {"kind":"event","type":"call_state","state":{"CallEnded":["The session was stopped",false]}}`

### Fix direction: choose one layer

The bug lives between two layers and either can carry the fix.

- **UI lock (recommended as the immediate fix).** Lock deletion of every
  contact while the call lifecycle is not idle, the way the call target is
  locked today, or remove the row now and issue `stopSession` once the call
  ends. `test/network_race_audit_test.dart` `ux-2` is the recreation for
  this contract.
- **Backend.** Retire only the removed peer's session instead of replacing the
  runtime, or defer the replacement while the call slot is not idle. A plain
  "do not advance" is not enough: `race_session_collision_stop_session_lets_parked_incoming_session_survive`
  relies on the revision to stop a parked incoming accept for the removed
  contact, so the directory would need to remember retired peers. The core and
  system tests above are the recreations for this contract.

  **Correction (2026-12-18 review).** That collision test parks a *bystander's*
  accept (contact C), not the removed contact's, and waits for the drain of a third
  session that only the revision bump triggers. It guards the bystander during a
  runtime replacement, so it must be rewritten around `restart_manager` if removal
  stops replacing the runtime. The [fix plan](../../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md) (phase 3) chooses the core fix
  and keeps removal's guarantees with a per-peer revision and token.

After fixing one layer, mark the other layer's recreations as ignored with a
note, since they assert the alternative contract.

### Validated against a candidate fix

Candidate: `remove_desired_contact_infallible` keeps the contact removal but
skips `advance`. The core test passes (the call survives) and the system
scenario passes. Reverted.

## facade-2: unbounded readiness waits when no manager applies the revision

**Status: Confirmed.**

The `restart_manager` surface was found independently by the runtime scope and
is recorded there as `runtime-1` with its reproduction
(`race_audit_runtime_restart_manager_never_returns_without_a_started_manager`,
[runtime.md](runtime.md)). This section keeps the two surfaces the runtime
scope did not look at.

### Where

- `rust/telepathy-core/src/internal/runtime/manager/mod.rs:99`
  `ManagerHandle::restart`: checks the call slot, advances the revision, then
  `wait_for_runtime_applied(revision).await` with no bound and no check of
  `self.started`.
- `rust/telepathy-core/src/internal/runtime/intent.rs:359`
  `PreparedIdentitySwitch::commit`: replaces the runtime, then the same
  unbounded wait.
- `runtime/intent.rs:237` `wait_for_runtime_applied`: returns only when the
  revision is applied, superseded, marked failed, or the manager stops.

The other runtime-dependent operations are bounded:
`start_session` (`manager/mod.rs:111`) rejects an unstarted manager with
`RuntimeNotReady` and waits under `START_SESSION_RUNTIME_TIMEOUT` (30 s,
`:38`); `await_runtime_applied` (`:170`) does the same for `start_call`,
`join_room` and `audio_test`.

### Mechanism

`restart` and `commit` wait for a revision that only a running manager task
applies. When none is running nothing ever wakes them: readiness stays
`Pending`, the revision is never superseded and the stop token is not
cancelled.

### Trigger

- A handle whose manager was never started, after `set_identity`. From the
  CLI: `set_identity` then `restart_manager` without `start_manager`.
- The same holds once the manager task is gone while the handle lives:
  `ManagerHandle::start` latches `started` and never clears it, so a later
  `start_manager` is a no-op and nothing applies the revision. Not forced
  here, because no public API ends the manager task without cancelling
  `stop_manager`.

### Symptom

- `restart_manager()` never returns. In the CLI it also parks the sequential
  command loop, so the `shutdown` sent afterwards is never acknowledged and
  the process has to be killed. In the app the restart button is on the failed
  manager chip (`contacts_list.dart:145`) and on the network settings save
  (`networking.dart:863`).
- `commit()` never returns while holding the session gate and the
  `IdentitySwitch` call slot. `switchActiveProfile`
  (`profiles_controller.dart:474-485`) awaits it with
  `_isIdentitySwitchPending` set, which queues every later profile operation
  behind it; meanwhile each session start waits on the gate and each call
  fails with `CallAlreadyActive`.

Today the app starts the manager before any of these can run, so the second
trigger is the reachable one; the finding is that two public operations lack
the bound the other three carry.

### Reproduction

| Test | Failure |
|---|---|
| `race_audit_facade_identity_switch_commit_before_first_start_never_returns` | `BUG facade-2: committing a prepared identity switch on a handle whose manager was never started did not return within 5 s; it waits for a revision nobody applies while holding the session gate and the call slot` |
| `race_audit_cli_restart_manager_before_first_start_never_answers` | `BUG facade-2: restart_manager before the first start_manager never answers (an unbounded wait on a revision nobody applies) and every later command queues behind it; restart ack=None shutdown acked=false exit=None` |

### Fix direction

Reject like `start_session`: when the manager is not started, return
`RuntimeNotReady` at once. `started` is known synchronously for `restart`;
`commit` needs the same fact, for example a flag on `RuntimeIntent` that
`ManagerHandle::start` sets. Where a wait is kept, bound it with
`START_SESSION_RUNTIME_TIMEOUT` as the other operations do.

### Validated against a candidate fix

Candidates: `restart` returns `RuntimeNotReady` when `!self.started`;
`commit` wraps its wait in a 2 s timeout and maps elapsed to
`RuntimeNotReady`. The commit test and the CLI test pass (the `restart`
surface is validated in [runtime.md](runtime.md)). Reverted.

### Resolution

A prepared switch checks the manager start latch before replacing the desired
identity and contacts. Commit and restart use the shared 30-second readiness
wait. C17 tightens
`race_audit_facade_identity_switch_commit_before_first_start_never_returns` to
require `RuntimeNotReady` and prove the gate and call slot are released.
`refused_switch_before_first_start_preserves_desired_runtime` checks the
desired revision, identity and contact list. The unchanged
`race_audit_cli_restart_manager_before_first_start_never_answers` checks the
error acknowledgement and that shutdown can follow it.

## Investigated and ruled out

- `restart_manager` checks the call slot before advancing: a call that starts
  in between is torn down, but the window is synchronous and cannot be forced
  through the public API.
- `set_identity` during an active call replaces the runtime like facade-1,
  but the app calls it once at startup (`main.dart:266`); profile switches
  go through the prepared switch, which holds the call slot.
- `audio_test` cleans the slot only after `reset_peer_output_volume` and
  `CallAudio::stop`; both can fail only through a poisoned mutex or a joined
  task that panicked.
- Hanging up while `startCall` waits for a session: the app cancels its start
  operation (`contact_widget.dart`, `cancelCurrentStartOperation`), which
  `start_call_with_operation` observes at every wait.
- Two concurrent `shutdown` calls, and `shutdown` racing `restart_manager`:
  the second join sees no task, and the restart fails with
  `RuntimeManagerStopped`.
- Two concurrent `prepare_identity_switch` calls: the session gate serializes
  them and the second waits for the first to commit or drop.


## Resolution: facade-1

Fixed in core by phase 3 of the [fix plan](../../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md#phase-3-removing-a-contact-retires-only-that-contact): removing a contact retires only that contact. `stop_session` moves the contact's peer revision on and cancels its peer token instead of replacing the runtime, so a call with another peer and every other session keep running. The peer revision keeps a start recorded before the removal from submitting, and the peer token ends the removed contact's dial, accept and lookup. See [contact-removal-replaced-the-runtime](../../solutions/runtime-errors/contact-removal-replaced-the-runtime-2026-12-18.md).

Regression tests: `race_audit_facade_removing_bystander_contact_ends_active_call` and `test_race_audit_removing_bystander_contact_keeps_active_call` (both pass unchanged), plus `contact_removal_supersedes_a_start_recorded_before_it`, `contact_removal_with_a_dial_in_flight_then_re_add_connects`, `contact_removal_refuses_the_removed_contacts_parked_accept` and `race_session_collision_restart_lets_parked_incoming_session_survive` (rewritten from the `stop_session` collision test). The UI-layer recreation (ux-2) was deleted, as this section's "after fixing one layer" note anticipated.
